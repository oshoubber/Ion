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
    #[cfg(test)]
    pub fn failed_for_test(message: &str) -> Self {
        let (send, _) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        if let Some((report, error)) = message.split_once('\n') {
            tx.send(report.to_string()).unwrap();
            tx.send(format!("end {error}")).unwrap();
        } else {
            tx.send(format!("end {message}")).unwrap();
        }
        Self {
            send,
            events,
            until: None,
            kept: false,
            automatic: false,
            verified: None,
        }
    }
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
        let read = self.c.read::<2312>(0x23F1B133, 1, Some(t))?;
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
            && self
                .verify_state(&self.b.initial, &self.b.table, Phase::Restore, None)
                .is_ok()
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
/// Read-only evidence from the initial post-write check. Send it back to the
/// editor only after a verified restore, never as instructions to the guard.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct CurveReport {
    pub reads: usize,
    pub repeated: bool,
    // Voltage, opening MHz, requested MHz, reported MHz.
    pub points: Vec<(i32, i32, i32, i32)>,
}
impl CurveReport {
    fn record(&mut self, before: &[(i32, i32)], expected: &[(i32, i32)], actual: &[(i32, i32)]) {
        let points = before
            .iter()
            .zip(expected)
            .zip(actual)
            .map(|((&(x, old), &(_, goal)), &(_, got))| (x, old, goal, got))
            .collect();
        self.repeated = self.reads > 0 && self.points == points;
        self.points = points;
        self.reads += 1;
    }
}

// Offset readback and frequencies come from separate driver calls. On the
// first verification only, allow the old clock, a clock still rising to its
// target, or a lower clock shared with an edit on the same original flat.
// Never retry a write, accept a different table/grid, or relax the final test.
fn verify_bins(
    before: &[(i32, i32)],
    expected: &[(i32, i32)],
    check_clock: impl Fn(usize) -> bool,
    mut read: impl FnMut() -> Fallible<Vec<(i32, i32)>>,
    mut settle: impl FnMut() -> Fallible<()>,
    allow_settle: bool,
) -> Fallible<()> {
    for attempt in 0..=3 {
        let actual = read()?;
        if actual.len() != expected.len() || before.len() != expected.len() {
            return Err("The number of voltage points changed.".into());
        }
        let mut largest = 0;
        let mut detail = None;
        let mut settling = true;
        for (i, ((&(x, y), &(mv, goal)), &(prior_x, old))) in
            actual.iter().zip(expected).zip(before).enumerate()
        {
            if x != mv || x != prior_x {
                return Err("The driver changed the voltage grid.".into());
            }
            if !check_clock(i) {
                continue;
            }
            let diff = y.abs_diff(goal);
            if diff > CURVE_TOLERANCE_MHZ as u32 {
                let shared_lower = y < goal
                    && goal < old
                    && (0..i)
                        .rev()
                        .take_while(|&j| before[j].1 == old)
                        .any(|j| expected[j].1.abs_diff(y) <= CURVE_TOLERANCE_MHZ as u32);
                settling &= y == old || (old < y && y < goal) || shared_lower;
                if diff > largest {
                    largest = diff;
                    detail = Some((x, goal, y));
                }
            }
        }
        let Some((mv, requested, got)) = detail else {
            return Ok(());
        };
        if !allow_settle || !settling || attempt == 3 {
            return Err(format!(
                "V/F at {mv} mV · requested {requested} MHz, driver reported {got} MHz."
            ));
        }
        settle()?;
    }
    unreachable!()
}
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Before,
    Trial,
    Kept,
    Restore,
}

impl Phase {
    fn monitoring(kept: bool) -> Self {
        if kept { Self::Kept } else { Self::Trial }
    }
}

fn check_table(
    b: &Board,
    table: &[i32; 2312],
    snapshot: &crate::curve_layout::Snapshot,
) -> Fallible<()> {
    if snapshot.layout != b.layout || snapshot.table.as_ref() != table {
        return Err("Driver curve layout or offsets changed".into());
    }
    if !snapshot
        .base
        .iter()
        .map(|p| p.0)
        .eq(b.base.iter().map(|p| p.0))
    {
        return Err("The driver changed the voltage grid.".into());
    }
    Ok(())
}
// The programmed offsets are the settings. Driver-reported frequencies
// also describe the current operating conditions. Check edited clocks
// through Keep, then monitor the settings without demanding frozen clocks.
fn verify_curve(
    b: &Board,
    d: &Draft,
    table: &[i32; 2312],
    phase: Phase,
    mut report: Option<&mut CurveReport>,
    mut read: impl FnMut() -> Fallible<crate::curve_layout::Snapshot>,
    settle: impl FnMut() -> Fallible<()>,
) -> Fallible<bool> {
    let mut read_checked = || -> Fallible<Vec<(i32, i32)>> {
        let snapshot = read()?;
        check_table(b, table, &snapshot)?;
        Ok(snapshot.base)
    };
    if matches!(phase, Phase::Kept | Phase::Restore) {
        let actual = read_checked()?;
        return Ok(phase == Phase::Restore
            && actual
                .iter()
                .zip(&b.base)
                .any(|(a, b)| a.1.abs_diff(b.1) > CURVE_TOLERANCE_MHZ as u32));
    }
    let expected: Vec<_> = b
        .base
        .iter()
        .map(|&(x, y)| {
            (
                x,
                if phase == Phase::Trial {
                    b.freq(d, x)
                } else {
                    y
                },
            )
        })
        .collect();
    let initial_write = report.is_some() && table != b.table.as_ref();
    verify_bins(
        &b.base,
        &expected,
        |i| {
            let word = crate::curve_layout::delta(i);
            phase == Phase::Before || b.table[word] != table[word] || b.base[i].1 != expected[i].1
        },
        || {
            let actual = read_checked()?;
            if let Some(report) = &mut report {
                report.record(&b.base, &expected, &actual);
            }
            Ok(actual)
        },
        settle,
        initial_write,
    )?;
    Ok(false)
}
impl Lease {
    // True indicates verified restoration with changed clock readings.
    fn verify_state(
        &self,
        d: &Draft,
        t: &[i32; 2312],
        phase: Phase,
        report: Option<&mut CurveReport>,
    ) -> Fallible<bool> {
        if self.sim {
            return Ok(false);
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
        if self.b.fans != 0 {
            let target = if d.mode == 0 { 0 } else { self.target };
            if !fan_readback(&self.c.fans()?.2, self.b.fans, target) {
                return Err("GPU fan count or control changed".into());
            }
        }
        if caps.curve {
            return verify_curve(
                &self.b,
                d,
                t,
                phase,
                report,
                || {
                    crate::curve_layout::Snapshot::read(&self.c, self.b.layout.arch)
                        .map_err(String::from)
                },
                || {
                    thread::sleep(Duration::from_millis(50));
                    let sample = self.c.sample();
                    if !matches!(sample.val[3], Some(temp) if temp>0 && temp<d.v[TEMP])
                        || (caps.voltage_sensor && sample.val[2].is_none())
                    {
                        return Err("Temperature cutoff or sensor lost".into());
                    }
                    Ok(())
                },
            );
        }
        Ok(false)
    }
}
fn monitor(
    l: &mut Lease,
    d: &Draft,
    t: &[i32; 2312],
    rx: Receiver<String>,
    out: &mut dyn Write,
    report: &mut CurveReport,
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
    l.verify_state(&l.b.initial, &l.b.table, Phase::Before, None)
        .map_err(|e| format!("Before applying · {e}"))?;
    l.apply(d, t, temp).map_err(|e| format!("Applying · {e}"))?;
    l.verify_state(d, t, Phase::Trial, Some(report))
        .map_err(|e| format!("Verifying · {e}"))?;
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
            l.verify_state(d, t, Phase::Trial, None)
                .map_err(|e| format!("Confirming · {e}"))?;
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
                l.verify_state(d, t, Phase::monitoring(l.kept), None)
                    .map_err(|e| format!("Monitoring · {e}"))?;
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
    if b.signature != sig {
        return Err("GPU settings changed during approval. Review the draft again.".into());
    }
    if key(&t) != expected {
        return Err("Driver plan changed during approval. Reopen Ion to refresh.".into());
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
    let mut report = CurveReport::default();
    let reason = monitor(&mut lease, &draft, &t, rx, out, &mut report)
        .err()
        .unwrap_or_default();
    // Only a real write followed by confirmed recovery can qualify for sign-in.
    let touched =
        lease.table || lease.clocks.contains(&true) || lease.volts || lease.power || lease.fan;
    let mut last_error = String::new();
    for _ in 0..3 {
        let written = lease.restore();
        let result = if touched {
            lease.verify_state(&lease.b.initial, &lease.b.table, Phase::Restore, None)
        } else {
            Ok(false)
        };
        if let Ok(drift) = &result
            && written
        {
            if !sim && lease.kept && reason == "Session ended" {
                if automatic {
                    crate::startup::complete()?
                } else if !*drift && touched && lease.b.clean_start() {
                    // Report the exact guarded plan, independent of editor state.
                    let id = crate::startup::fingerprint(&lease.b, &draft)?;
                    let _ = writeln!(
                        out,
                        "verified {}",
                        serde_json::to_string(&id).map_err(|e| e.to_string())?
                    );
                }
            }
            if !sim
                && !automatic
                && touched
                && reason.starts_with("Verifying · V/F at ")
                && let Ok(json) = serde_json::to_string(&report)
            {
                let _ = writeln!(out, "curve-report {json}");
            }
            let _ = writeln!(
                out,
                "end {reason} · {}",
                if sim {
                    "Simulation finished"
                } else if !touched {
                    "No settings written"
                } else if *drift {
                    "Original controls verified. Live clock readings changed."
                } else {
                    "Original settings retained or restored"
                }
            );
            return Ok(());
        }
        last_error = result
            .err()
            .unwrap_or_else(|| "Driver rejected a restore command".into());
        thread::sleep(Duration::from_millis(400))
    }
    Err(format!(
        "Restore unverified. {last_error}. Check fans and GPU settings immediately. Original error: {reason}"
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve_layout::{Snapshot, Table, delta};

    fn snapshot(b: &Board, d: &Draft) -> Snapshot {
        let table = b.plan(d).unwrap();
        Snapshot {
            layout: b.layout,
            base: b.base.iter().map(|&(x, _)| (x, b.freq(d, x))).collect(),
            offsets: (0..b.base.len()).map(|i| table[delta(i)]).collect(),
            table,
        }
    }
    fn check_readback(b: &Board, d: &Draft, phase: Phase, sample: Snapshot) -> Fallible<bool> {
        let table: Box<Table> = b.plan(d)?;
        let mut sample = Some(sample);
        verify_curve(
            b,
            d,
            &table,
            phase,
            None,
            || Ok(sample.take().unwrap()),
            || panic!("unexpected retry"),
        )
    }
    #[test]
    fn game_load_can_change_reported_clocks_without_changing_programmed_settings() {
        let mut b = crate::checks::fixture();
        b.base[1] = (631, 1095);
        b.initial.lines[0].points[1] = b.base[1];
        let mut d = b.initial.clone();
        d.lines[0].points[2].1 += 30;
        let mut initial = snapshot(&b, &b.initial);
        initial.base[1].1 = 1140;
        assert!(check_readback(&b, &b.initial, Phase::Before, initial).is_err());
        let mut trial = snapshot(&b, &d);
        assert_eq!(trial.table[delta(1)], b.table[delta(1)]);
        assert_ne!(trial.table[delta(2)], b.table[delta(2)]);
        trial.base[1].1 = 1140;
        assert!(!check_readback(&b, &d, Phase::monitoring(false), trial).unwrap());
        let mut mismatch = snapshot(&b, &d);
        mismatch.base[1].1 = 1140;
        mismatch.base[2].1 += 16;
        let error = check_readback(&b, &d, Phase::Trial, mismatch).unwrap_err();
        assert!(error.contains("870 mV"));
        let mut kept = snapshot(&b, &d);
        for p in &mut kept.base {
            p.1 += 45;
        }
        assert!(!check_readback(&b, &d, Phase::monitoring(true), kept).unwrap());
        let mut restored = snapshot(&b, &b.initial);
        restored.base[1].1 = 1140;
        assert!(check_readback(&b, &b.initial, Phase::Restore, restored).unwrap());
        assert!(!check_readback(&b, &b.initial, Phase::Restore, snapshot(&b, &b.initial)).unwrap());
    }

    #[test]
    fn drift_never_hides_changed_controls_or_voltage_grid() {
        let b = crate::checks::fixture();
        let mut edit = b.initial.clone();
        edit.lines[0].points[2].1 += 30;
        for phase in [Phase::Before, Phase::Trial, Phase::Kept, Phase::Restore] {
            let d = if matches!(phase, Phase::Before | Phase::Restore) {
                &b.initial
            } else {
                &edit
            };
            for corrupt in [
                (|s: &mut Snapshot| s.table[delta(2)] += 1) as fn(&mut Snapshot),
                |s| s.table[2311] ^= 1,
                |s| s.table[delta(130)] += 1000,
                |s| s.layout.mask[0] ^= 1,
                |s| s.base[0].0 += 1,
                |s| {
                    s.base.pop();
                },
            ] {
                let mut sample = snapshot(&b, d);
                sample.base[1].1 += 45;
                corrupt(&mut sample);
                assert!(check_readback(&b, d, phase, sample).is_err());
            }
        }
    }

    #[test]
    fn repeated_lower_clocks_never_count_as_a_verified_write() {
        for (before, requested, actual) in [
            (
                vec![(725, 480), (770, 480), (790, 480)],
                vec![(725, 419), (770, 461), (790, 480)],
                vec![(725, 420), (770, 420), (790, 480)],
            ),
            (
                vec![(875, 1770), (900, 1800)],
                vec![(875, 1905), (900, 1905)],
                vec![(875, 1885), (900, 1905)],
            ),
        ] {
            let mut report = CurveReport::default();
            let mut waits = 0;
            let failure = verify_bins(
                &before,
                &requested,
                |_| true,
                || {
                    report.record(&before, &requested, &actual);
                    Ok(actual.clone())
                },
                || {
                    waits += 1;
                    Ok(())
                },
                true,
            )
            .unwrap_err();
            assert_eq!(waits, 3);
            assert_eq!(report.reads, 4);
            assert!(report.repeated);
            assert!(
                failure.contains("461 MHz, driver reported 420 MHz")
                    || failure.contains("1905 MHz, driver reported 1885 MHz")
            );
            let mut samples = [actual.clone(), requested.clone()].into_iter();
            verify_bins(
                &before,
                &requested,
                |_| true,
                || Ok(samples.next().unwrap()),
                || Ok(()),
                true,
            )
            .unwrap();
            assert!(
                verify_bins(
                    &before,
                    &requested,
                    |_| true,
                    || Ok(actual.clone()),
                    || panic!("active trial"),
                    false
                )
                .is_err()
            );
        }
    }

    #[test]
    fn only_the_initial_read_can_wait_for_the_original_clock() {
        let before = [(700, 480), (725, 480)];
        let expected = [(700, 434), (725, 434)];
        let mut samples = [before, [(700, 435), (725, 449)]].into_iter();
        let mut waits = 0;
        verify_bins(
            &before,
            &expected,
            |_| true,
            || Ok(samples.next().unwrap().to_vec()),
            || {
                waits += 1;
                Ok(())
            },
            true,
        )
        .unwrap();
        assert_eq!(waits, 1);
        let error = verify_bins(
            &before,
            &expected,
            |_| true,
            || Ok(before.to_vec()),
            || panic!("No grace period in an active trial"),
            false,
        )
        .unwrap_err();
        assert!(error.contains("700 mV") && error.contains("434 MHz") && error.contains("480 MHz"));
        let mut waits = 0;
        assert!(
            verify_bins(
                &before,
                &expected,
                |_| true,
                || Ok(before.to_vec()),
                || {
                    waits += 1;
                    Ok(())
                },
                true
            )
            .is_err()
        );
        assert_eq!(waits, 3);
    }
    #[test]
    fn unexpected_curve_changes_never_get_a_grace_period() {
        let before = [(700, 480), (725, 480)];
        let expected = [(700, 434), (725, 434)];
        for v in [
            vec![(700, 480), (725, 450)],
            vec![(700, 434), (720, 434)],
            vec![(700, 434)],
        ] {
            assert!(
                verify_bins(
                    &before,
                    &expected,
                    |_| true,
                    || Ok(v.clone()),
                    || panic!("Unexpected retry"),
                    true
                )
                .is_err()
            );
        }
        let message = verify_bins(
            &before,
            &expected,
            |_| true,
            || Ok(before.to_vec()),
            || Err("Sensor lost".into()),
            true,
        )
        .unwrap_err();
        assert_eq!(message, "Sensor lost");
    }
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
