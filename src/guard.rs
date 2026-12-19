//! Short-lived child process. Owns the original snapshot until restoration has been verified.
use crate::{
    gpu::{Card, Fallible, check, nvml},
    model::*,
};
use std::{
    io::{BufRead, Write},
    process::{ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        System::{
            Diagnostics::ToolHelp::*, LibraryLoader::GetProcAddress, Threading::CreateMutexW,
        },
    },
    core::PCSTR,
};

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
    pub send: ChildStdin,
    pub events: Receiver<String>,
    pub until: Option<Instant>,
    pub kept: bool,
}
impl Session {
    pub fn launch(b: &Board, d: &Draft, dry: bool) -> Fallible<Self> {
        let plan = b.plan(d)?;
        let mut proc = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
            .arg(if dry { "--simulate-guard" } else { "--guard" })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut send = proc.stdin.take().unwrap();
        writeln!(send, "{}\n{}\n{}", b.signature, d.serialize(), key(&plan))
            .map_err(|e| e.to_string())?;
        let (tx, events) = mpsc::channel();
        thread::spawn(move || {
            for s in std::io::BufReader::new(proc.stdout.take().unwrap())
                .lines()
                .map_while(Result::ok)
            {
                if tx.send(s).is_err() {
                    break;
                }
            }
            let _ = proc.wait();
        });
        Ok(Self {
            send,
            events,
            until: None,
            kept: false,
        })
    }
    pub fn signal(&mut self, s: &str) {
        let _ = writeln!(self.send, "{s}");
    }
}
fn key(t: &[i32; 2312]) -> String {
    (0..132)
        .map(|i| t[22 + i * 9].to_string())
        .collect::<Vec<_>>()
        .join(",")
}
struct Lease {
    c: Card,
    b: Board,
    sim: bool,
    table: bool,
    volts: bool,
    power: bool,
    fan: bool,
    target: i32,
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
        let mut tmp = *t;
        tmp[1..9].copy_from_slice(&self.b.mask);
        // The driver returns this exact versioned 9248-byte table. Only modify the delta words.
        unsafe { self.c.api(0x0733E009, &mut tmp) }?;
        let read = self.c.read::<2312>(0x23F1B133, 1, Some(&tmp))?;
        if key(&read) != key(t) {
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
            if failed || self.c.fans()?.2.iter().any(|v| v.0 != 0) {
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
            if self
                .c
                .fans()?
                .2
                .iter()
                .any(|v| v.0 != 1 || (v.1 - value).abs() > 1)
            {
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
        if key(t) != key(&self.b.table) {
            self.table = true;
            self.set_table(t)?
        }
        Ok(())
    }
    fn restore(&mut self) -> bool {
        if self.fan && self.fans(0).is_ok() {
            self.fan = false
        }
        if self.volts && self.set_boost(self.b.initial.v[VOLT]).is_ok() {
            self.volts = false
        }
        if self.table && self.set_table(&self.b.table).is_ok() {
            self.table = false
        }
        if self.power && self.set_power(self.b.power).is_ok() {
            self.power = false
        }
        !self.table && !self.volts && !self.power && !self.fan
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
fn monitor(l: &mut Lease, d: &Draft, t: &[i32; 2312], rx: Receiver<String>) -> Fallible<()> {
    let limit = d.v[TEMP];
    let temp = l.c.sample().val[3]
        .filter(|v| *v < limit - 2)
        .ok_or("GPU is too warm or sensor unavailable")?;
    if !l.sim && conflict() {
        return Err("Close Afterburner and other tuners first".into());
    }
    l.apply(d, t, temp)?;
    let start = Instant::now();
    let mut pulse = start;
    let mut last = start;
    let mut watch = Watch::default();
    println!("trial");
    loop {
        let event = match rx.recv_timeout(Duration::from_millis(480)) {
            Ok(s) => s,
            Err(mpsc::RecvTimeoutError::Timeout) => String::new(),
            Err(_) => return Err("Editor closed".into()),
        };
        if event == "beat" {
            pulse = Instant::now()
        }
        let temp = l.c.sample().val[3];
        if watch.check(start.elapsed(), pulse.elapsed(), &event, temp, limit)? {
            println!("kept")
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
                if l.table && key(&l.c.read::<2312>(0x23F1B133, 1, Some(t))?) != key(t) {
                    return Err("Driver state changed".into());
                }
                if l.fan
                    && l.c
                        .fans()?
                        .2
                        .iter()
                        .any(|f| f.0 != 1 || (f.1 - l.target).abs() > 1)
                {
                    return Err("Fan control lost".into());
                }
            }
        }
    }
}
pub fn run(sim: bool) -> Fallible<()> {
    let sim = sim || cfg!(feature = "rehearsal");
    let mut input = std::io::stdin().lock().lines();
    let mut next = || {
        input
            .next()
            .and_then(|x| x.ok())
            .filter(|s| s.len() < 8192)
            .ok_or("Missing trial data")
    };
    let sig = next()?;
    let draft = Draft::parse(&next()?).ok_or("Invalid trial data")?;
    let expected = next()?;
    drop(input);
    // No privileged service or automatic elevation. The session mutex is released on process exit.
    let _lock = unsafe { CreateMutexW(None, false, windows::core::w!("Local\\Ion.Gpu.Trial.1")) }
        .map_err(|_| "Cannot lock GPU")?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Err("Another Ion session is active".into());
    }
    let c = Card::open()?;
    let b = Board::read(&c)?;
    let t = b.plan(&draft)?;
    if b.signature != sig || key(&t) != expected {
        return Err("GPU settings changed. Reopen Ion before applying.".into());
    }
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for s in std::io::stdin().lock().lines().map_while(Result::ok) {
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
        power: false,
        volts: false,
        fan: false,
        target: 0,
    };
    let reason = monitor(&mut lease, &draft, &t, rx)
        .err()
        .unwrap_or_default();
    for _ in 0..3 {
        if lease.restore() {
            println!(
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
    Err("Restore unverified. Check fans and GPU settings immediately.".into())
}
#[cfg(test)]
mod tests {
    use super::*;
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
