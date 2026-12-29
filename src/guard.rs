//! Short-lived child process. Owns the original snapshot until restoration has been verified.
#[cfg(not(feature = "rehearsal"))]
use crate::gpu::{check, nvml};
use crate::{
    gpu::{Card, Fallible},
    model::*,
};
use std::{
    io::{BufRead, Write},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::*,
    System::{Diagnostics::ToolHelp::*, Threading::CreateMutexW},
};
#[cfg(not(feature = "rehearsal"))]
use windows::{Win32::System::LibraryLoader::GetProcAddress, core::PCSTR};

pub fn conflict() -> bool {
    // SAFETY: snapshot handle is always closed. Failure to enumerate fails closed.
    unsafe {
        let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return true;
        };
        let mut ent = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as _,
            ..Default::default()
        };
        let mut found = true;
        if Process32FirstW(h, &mut ent).is_ok() {
            loop {
                let exe =
                    String::from_utf16_lossy(ent.szExeFile.split(|v| *v == 0).next().unwrap())
                        .to_ascii_lowercase();
                if [
                    "msiafterburner.exe",
                    "precisionx_x64.exe",
                    "gputweakiii.exe",
                ]
                .contains(&exe.as_str())
                {
                    break;
                }
                if Process32NextW(h, &mut ent).is_err() {
                    found = GetLastError() != ERROR_NO_MORE_FILES;
                    break;
                }
            }
        }
        let _ = CloseHandle(h);
        found
    }
}
pub struct Session {
    send: mpsc::Sender<String>,
    pub events: Receiver<String>,
    pub until: Option<Instant>,
    pub kept: bool,
    pub automatic: bool,
    pub verified: Option<[u8; 32]>,
}
impl Session {
    pub fn launch(b: &Board, d: &Draft, dry: bool) -> Fallible<Self> {
        Self::start(b, d, dry, false)
    }
    pub fn start(b: &Board, d: &Draft, dry: bool, automatic: bool) -> Fallible<Self> {
        let encoded = crate::storage::pack(d)?;
        let plan = b.plan(d)?;
        let payload = format!(
            "{}\n{}\n{}\n{}\n",
            b.signature,
            encoded,
            key(&plan),
            if automatic { "startup" } else { "manual" }
        );
        let (tx, events) = mpsc::channel();
        let (send, signals) = mpsc::channel::<String>();
        // The editor remains responsive during UAC. Drop a pending trial if the
        // user cancels or closes Ion before approval arrives.
        thread::spawn(move || {
            let launch = || -> Fallible<()> {
                let mut child = None;
                let (mut input, output): (Box<dyn Write + Send>, Box<dyn std::io::Read + Send>) =
                    if !dry && !automatic && crate::elevation::needed() {
                        let (send, recv) = crate::elevation::launch()?;
                        (Box::new(send), Box::new(recv))
                    } else {
                        let mut proc =
                            Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
                                .arg(if dry { "--simulate-guard" } else { "--guard" })
                                .stdin(Stdio::piped())
                                .stdout(Stdio::piped())
                                .spawn()
                                .map_err(|e| e.to_string())?;
                        let input = proc.stdin.take().unwrap();
                        let output = proc.stdout.take().unwrap();
                        child = Some(proc);
                        (Box::new(input), Box::new(output))
                    };
                loop {
                    match signals.try_recv() {
                        Ok(s) if s == "beat" => continue,
                        Err(mpsc::TryRecvError::Empty) => break,
                        _ => return Err("Trial cancelled before applying.".into()),
                    }
                }
                input
                    .write_all(payload.as_bytes())
                    .map_err(|e| e.to_string())?;
                thread::spawn(move || {
                    for s in signals {
                        if writeln!(input, "{s}").is_err() {
                            break;
                        }
                    }
                });
                for s in std::io::BufReader::new(output)
                    .lines()
                    .map_while(Result::ok)
                {
                    if tx.send(s).is_err() {
                        break;
                    }
                }
                if let Some(mut child) = child {
                    let _ = child.wait();
                }
                Ok(())
            };
            if let Err(e) = launch() {
                let _ = tx.send(format!("end {e}"));
            }
        });
        Ok(Self {
            send,
            events,
            until: None,
            kept: false,
            automatic,
            verified: None,
        })
    }
    pub fn signal(&mut self, s: &str) {
        let _ = self.send.send(s.to_owned());
    }
}
pub(crate) fn key(t: &[i32; 2312]) -> String {
    // Bind the complete versioned table, including its mask, untouched
    // domains and every possible offset, to the guard and startup permits.
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    for word in t {
        digest.update(&word.to_le_bytes());
    }
    format!("{:x?}", digest.finish().as_ref())
}
fn fan_readback(fans: &[(i32, i32)], expected: usize, target: i32) -> bool {
    expected > 0
        && fans.len() == expected
        && fans.iter().all(|&(mode, duty)| {
            if target == 0 {
                mode == 0
            } else {
                mode == 1 && (1..=100).contains(&duty) && duty.abs_diff(target) <= 1
            }
        })
}
struct Lease {
    c: Card,
    b: Board,
    sim: bool,
    table: bool,
    clocks: [bool; 2],
    volts: bool,
    power: bool,
    fan: bool,
    target: i32,
    kept: bool,
}
#[cfg(feature = "rehearsal")]
impl Lease {
    fn apply(&mut self, _: &Draft, _: &[i32; 2312], _: i32) -> Fallible<()> {
        assert!(self.sim);
        Ok(())
    }
    fn restore(&mut self) -> bool {
        true
    }
    fn fans(&mut self, _: i32) -> Fallible<()> {
        Ok(())
    }
}
#[cfg(not(feature = "rehearsal"))]
impl Lease {
    fn set_table(&self, t: &[i32; 2312]) -> Fallible<()> {
        if !self.b.caps.curve {
            return Err("Voltage curve unavailable".into());
        }
        let mut tmp = *t;
        tmp[1..9].copy_from_slice(&self.b.layout.mask);
        // The driver returns this exact versioned 9248-byte table. Only modify the delta words.
        unsafe { self.c.api(0x0733E009, &mut tmp) }?;
        let read = self.c.read::<2312>(0x23F1B133, 1, Some(&tmp))?;
        if &read != t {
            return Err("Curve verification failed".into());
        }
        Ok(())
    }
    fn set_boost(&self, v: i32) -> Fallible<()> {
        let mut data = self.c.read::<10>(0x9DF23CA1, 1, None)?;
        data[1] = v;
        unsafe { self.c.api(0xB9306D9B, &mut data) }?;
        if self.c.read::<10>(0x9DF23CA1, 1, None)?[1] != v {
            return Err("Voltage boost rejected".into());
        }
        Ok(())
    }
    fn set_power(&self, v: i32) -> Fallible<()> {
        unsafe {
            check(
                nvml!(
                    self.c.ml,
                    "nvmlDeviceSetPowerManagementLimit",
                    unsafe extern "C" fn(usize, i32) -> i32
                )(self.c.dev, v),
                "Power limit",
            )?
        };
        if self.c.power()?[0] != v {
            return Err("Power verification failed".into());
        }
        Ok(())
    }
    fn fans(&mut self, value: i32) -> Fallible<()> {
        if self.sim {
            return Ok(());
        }
        if !self.b.caps.fan {
            return Err("No verified fan restore path".into());
        }
        let n = self.b.fans as i32;
        if value == 0 {
            let mut failed = false;
            for i in 0..n {
                unsafe {
                    failed |= nvml!(
                        self.c.ml,
                        "nvmlDeviceSetDefaultFanSpeed_v2",
                        unsafe extern "C" fn(usize, i32) -> i32
                    )(self.c.dev, i)
                        != 0
                }
            }
            if failed || !fan_readback(&self.c.fans()?.2, self.b.fans, 0) {
                return Err("Fan restore failed".into());
            }
        } else {
            if !(self.b.bounds[FAN].0..=100).contains(&value) {
                return Err("Invalid fan duty".into());
            }
            self.fan = true;
            for i in 0..n {
                unsafe {
                    check(
                        nvml!(
                            self.c.ml,
                            "nvmlDeviceSetFanSpeed_v2",
                            unsafe extern "C" fn(usize, i32, i32) -> i32
                        )(self.c.dev, i, value),
                        "Fan control",
                    )?
                }
            }
            if !fan_readback(&self.c.fans()?.2, self.b.fans, value) {
                return Err("Fan target not accepted".into());
            }
        }
        self.target = value;
        Ok(())
    }
    fn apply(&mut self, d: &Draft, t: &[i32; 2312], temp: i32) -> Fallible<()> {
        if self.sim {
            return Ok(());
        }
        if d.mode > 0 {
            self.fans(d.fan_value(temp))?
        }
        if self.b.mw(d) != self.b.power {
            self.power = true;
            self.set_power(self.b.mw(d))?
        }
        if d.v[VOLT] != self.b.initial.v[VOLT] {
            self.volts = true;
            self.set_boost(d.v[VOLT])?
        }
        if !self.b.caps.curve {
            for (index, domain) in [(CORE, 0), (MEM, 2)] {
                if d.v[index] != self.b.initial.v[index] {
                    self.clocks[index] = true;
                    crate::clock_offsets::set(&self.c, domain, d.v[index])?;
                }
            }
        }
        if t != self.b.table.as_ref() {
            self.table = true;
            self.set_table(t)?
        }
        Ok(())
    }
    fn restore(&mut self) -> bool {
        // A rejected write may leave the original state intact. Check the
        // driver before repeating a setter that may have been denied.
        if (self.table || self.clocks.contains(&true) || self.volts || self.power || self.fan)
            && self.verify(&self.b.initial, &self.b.table, true).is_ok()
        {
            self.table = false;
            self.clocks = [false; 2];
            self.volts = false;
            self.power = false;
            self.fan = false;
            return true;
        }
        if self.fan && self.fans(0).is_ok() {
            self.fan = false
        }
        if self.volts && self.set_boost(self.b.initial.v[VOLT]).is_ok() {
            self.volts = false
        }
        if self.table && self.set_table(&self.b.table).is_ok() {
            self.table = false
        }
        for (index, domain) in [(MEM, 2), (CORE, 0)] {
            if self.clocks[index]
                && crate::clock_offsets::restore(&self.c, domain, self.b.initial.v[index]).is_ok()
            {
                self.clocks[index] = false;
            }
        }
        if self.power && self.set_power(self.b.power).is_ok() {
            self.power = false
        }
        !self.table && !self.clocks.contains(&true) && !self.volts && !self.power && !self.fan
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.restore();
    }
}
#[derive(Default)]
struct Watch {
    kept: bool,
}
impl Watch {
    fn check(
        &mut self,
        elapsed: Duration,
        stale: Duration,
        event: &str,
        temp: Option<i32>,
        limit: i32,
    ) -> Fallible<bool> {
        if !matches!(temp,Some(v) if v>0 && v<limit) {
            return Err("Temperature cutoff or sensor lost".into());
        }
        if stale >= Duration::from_secs(4) {
            return Err("Editor stopped responding".into());
        }
        if !self.kept && elapsed >= Duration::from_secs(15) {
            return Err("Trial expired".into());
        }
        if event == "stop" {
            return Err("Session ended".into());
        }
        if event == "keep" && !self.kept {
            self.kept = true;
            return Ok(true);
        }
        Ok(false)
    }
}
impl Lease {
    // Verify the actual V/F bins as well as the requested offset words. A
    // matching API return code alone does not establish that the curve took.
    fn verify(&self, d: &Draft, t: &[i32; 2312], restoring: bool) -> Fallible<()> {
        if self.sim {
            return Ok(());
        }
        let caps = self.b.caps;
        if !caps.curve {
            for (index, domain) in [(CORE, 0), (MEM, 2)] {
                if caps.control(index)
                    && crate::clock_offsets::range(self.c.clocks(domain)?, domain).map(|r| r.0)
                        != Some(d.v[index])
                {
                    return Err("P0 clock offset changed".into());
                }
            }
        }
        if caps.power && self.c.power()?[0] != self.b.mw(d) {
            return Err("Power limit changed".into());
        }
        if caps.boost_readable && self.c.read::<10>(0x9DF23CA1, 1, None)?[1] != d.v[VOLT] {
            return Err("Voltage boost changed".into());
        }
        if caps.curve {
            let snapshot = crate::curve_layout::Snapshot::read(&self.c, self.b.layout.arch)
                .map_err(String::from)?;
            if snapshot.layout != self.b.layout || snapshot.table.as_ref() != t {
                return Err("Driver curve layout or offsets changed".into());
            }
            let actual = snapshot.base;
            if actual.len() != self.b.base.len()
                || actual
                    .iter()
                    .zip(&self.b.base)
                    .any(|(&(x, y), &(old_x, old_y))| {
                        let expected = if restoring {
                            old_y
                        } else {
                            self.b.freq(d, old_x)
                        };
                        x != old_x || (y - expected).abs() > 15
                    })
            {
                return Err("Driver V/F curve differs from requested settings".into());
            }
        }
        if self.b.fans != 0 {
            let target = if d.mode == 0 { 0 } else { self.target };
            if !fan_readback(&self.c.fans()?.2, self.b.fans, target) {
                return Err("GPU fan count or control changed".into());
            }
        }
        Ok(())
    }
}
fn monitor(
    l: &mut Lease,
    d: &Draft,
    t: &[i32; 2312],
    rx: Receiver<String>,
    out: &mut dyn Write,
) -> Fallible<()> {
    let limit = d.v[TEMP];
    let initial = l.c.sample();
    let temp = initial.val[3]
        .filter(|v| *v > 0 && *v < limit - 2)
        .ok_or("GPU is too warm or sensor unavailable")?;
    if !l.sim && conflict() {
        return Err("Close Afterburner and other tuners first".into());
    }
    if !l.sim && l.b.caps.voltage_sensor && initial.val[2].is_none() {
        return Err("Voltage sensor unavailable".into());
    }
    l.verify(&l.b.initial, &l.b.table, true)?;
    l.apply(d, t, temp)?;
    l.verify(d, t, false)?;
    let start = Instant::now();
    let mut pulse = start;
    let mut last = start;
    let mut watch = Watch::default();
    writeln!(out, "trial").map_err(|_| "Editor closed")?;
    loop {
        let event = match rx.recv_timeout(Duration::from_millis(480)) {
            Ok(s) => s,
            Err(mpsc::RecvTimeoutError::Timeout) => String::new(),
            Err(_) => return Err("Editor closed".into()),
        };
        if event == "beat" {
            pulse = Instant::now()
        }
        let sample = l.c.sample();
        let temp = sample.val[3];
        if !l.sim && l.b.caps.voltage_sensor && sample.val[2].is_none() {
            return Err("Voltage sensor lost".into());
        }
        if watch.check(start.elapsed(), pulse.elapsed(), &event, temp, limit)? {
            l.verify(d, t, false)?;
            l.kept = true;
            writeln!(out, "kept").map_err(|_| "Editor closed")?
        }
        if d.mode != 0 {
            let desired = d.fan_value(temp.unwrap());
            if desired > l.target || desired + 2 < l.target {
                l.fans(desired)?
            }
        }
        if last.elapsed().as_secs() >= 2 {
            last = Instant::now();
            if !l.sim {
                if conflict() {
                    return Err("Another tuner opened".into());
                }
                l.verify(d, t, false)?;
            }
        }
    }
}
pub fn serve(
    sim: bool,
    manual_only: bool,
    input: impl std::io::Read + Send + 'static,
    mut out: impl Write,
) {
    if let Err(e) = run(sim, manual_only, input, &mut out) {
        let _ = writeln!(out, "end {e}");
    }
}
fn run(
    sim: bool,
    manual_only: bool,
    input: impl std::io::Read + Send + 'static,
    out: &mut dyn Write,
) -> Fallible<()> {
    let sim = sim || cfg!(feature = "rehearsal");
    let mut input = std::io::BufReader::new(input).lines();
    let mut next = || {
        input
            .next()
            .and_then(|x| x.ok())
            .filter(|s| s.len() <= 32768)
            .ok_or("Missing trial data")
    };
    let sig = next()?;
    let encoded = next()?;
    let expected = next()?;
    let automatic = match next()?.as_str() {
        "manual" => false,
        "startup" if !sim && !manual_only => true,
        _ => return Err("Invalid guard mode".into()),
    };
    // The session mutex is released on process exit.
    let _lock = unsafe { CreateMutexW(None, false, windows::core::w!("Local\\Ion.Gpu.Trial.1")) }
        .map_err(|_| "Cannot lock GPU")?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Err("Another Ion session is active".into());
    }
    let c = Card::open()?;
    let b = Board::read(&c)?;
    let draft = crate::storage::unpack(&encoded, &b)?;
    let t = b.plan(&draft)?;
    if b.signature != sig || key(&t) != expected {
        return Err("GPU settings changed. Reopen Ion before applying.".into());
    }
    if automatic {
        crate::startup::begin(&b, &draft)?
    }
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for s in input.map_while(Result::ok) {
            if tx.send(s).is_err() {
                break;
            }
        }
    });
    let mut lease = Lease {
        c,
        b,
        sim,
        table: false,
        clocks: [false; 2],
        power: false,
        volts: false,
        fan: false,
        target: 0,
        kept: false,
    };
    let reason = monitor(&mut lease, &draft, &t, rx, out)
        .err()
        .unwrap_or_default();
    // Only a real write followed by confirmed recovery can qualify for sign-in.
    let touched =
        lease.table || lease.clocks.contains(&true) || lease.volts || lease.power || lease.fan;
    for _ in 0..3 {
        if lease.restore()
            && (!touched || lease.verify(&lease.b.initial, &lease.b.table, true).is_ok())
        {
            if !sim && lease.kept && reason == "Session ended" {
                if automatic {
                    crate::startup::complete()?
                } else if touched && lease.b.clean_start() {
                    // Report the exact guarded plan, independent of editor state.
                    let id = crate::startup::fingerprint(&lease.b, &draft)?;
                    let _ = writeln!(
                        out,
                        "verified {}",
                        serde_json::to_string(&id).map_err(|e| e.to_string())?
                    );
                }
            }
            let _ = writeln!(
                out,
                "end {reason} · {}",
                if sim {
                    "Simulation finished"
                } else {
                    "Original settings retained or restored"
                }
            );
            return Ok(());
        }
        thread::sleep(Duration::from_millis(400))
    }
    Err(format!(
        "Restore unverified. Check fans and GPU settings immediately. Original error: {reason}"
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verify_all_fans_on_keep_and_rollback() {
        assert!(fan_readback(&[(1, 40), (1, 41)], 2, 40));
        assert!(fan_readback(&[(0, 0), (0, 45)], 2, 0));
        assert!(!fan_readback(&[(1, 40)], 2, 40));
        assert!(!fan_readback(&[(0, 40), (1, 40)], 2, 0));
        assert!(!fan_readback(&[(1, 40), (1, i32::MIN)], 2, 40));
        assert!(!fan_readback(&[], 0, 0));
    }
    #[test]
    fn guard_key_covers_last_slot_and_domain_mask() {
        let mut t = [0; 2312];
        let initial = key(&t);
        t[crate::curve_layout::delta(254)] = 15;
        assert_ne!(key(&t), initial);
        t[crate::curve_layout::delta(254)] = 0;
        t[8] = 1;
        assert_ne!(key(&t), initial);
    }
    #[test]
    fn stop_conditions() {
        let mut w = Watch::default();
        let sec = Duration::from_secs;
        assert!(w.check(sec(15), sec(0), "keep", Some(45), 80).is_err());
        assert!(w.check(sec(14), sec(0), "keep", Some(45), 80).unwrap());
        assert!(w.check(sec(99), sec(0), "", Some(45), 80).is_ok());
        for (age, t, cmd) in [
            (4, Some(45), ""),
            (0, None, ""),
            (0, Some(80), ""),
            (0, Some(45), "stop"),
        ] {
            assert!(w.check(sec(99), sec(age), cmd, t, 80).is_err())
        }
    }
}
