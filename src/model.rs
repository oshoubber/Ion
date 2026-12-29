use crate::{
    curve_layout::{Layout, Snapshot, delta},
    gpu::{Card, Fallible},
};

pub const CORE: usize = 0;
pub const MEM: usize = 1;
pub const POWER: usize = 2;
pub const TEMP: usize = 3;
pub const VOLT: usize = 4;
pub const FAN: usize = 5;
pub const X: usize = 6;
pub const Y: usize = 7;
pub const CURVE_TOLERANCE_MHZ: i32 = 15;

pub const NAMES: [&str; 8] = [
    "Core offset",
    "Memory offset",
    "Power limit",
    "Temp cutoff",
    "Voltage boost",
    "Fan speed",
    "Voltage",
    "Frequency",
];
pub const UNITS: [&str; 8] = ["MHz", "MHz", "%", "°C", "%", "%", "mV", "MHz"];
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    pub curve: bool,
    pub core: bool,
    pub memory: bool,
    pub power: bool,
    pub fan: bool,
    pub boost: bool,
    pub curve_reason: &'static str,
    pub fan_reason: &'static str,
    pub voltage_sensor: bool,
    pub boost_readable: bool,
}
impl Capabilities {
    pub fn graph(self, tab: usize) -> bool {
        if tab == 0 { self.curve } else { self.fan }
    }
    pub fn control(self, i: usize) -> bool {
        match i {
            CORE => self.core,
            MEM => self.memory,
            VOLT => self.boost,
            POWER => self.power,
            TEMP => true,
            FAN => self.fan,
            _ => false,
        }
    }
}
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Line {
    pub points: Vec<(i32, i32)>,
}
impl Line {
    pub fn at(&self, x: i32) -> i32 {
        let p = &self.points;
        let i = p.partition_point(|(a, _)| *a < x);
        if i == 0 {
            return p[0].1;
        }
        if i == p.len() {
            return p[i - 1].1;
        }
        let (a, b) = p[i - 1];
        let (c, d) = p[i];
        b + ((d - b) as f64 * (x - a) as f64 / (c - a) as f64).round() as i32
    }
    pub fn nearest(&self, x: i32) -> usize {
        self.points
            .iter()
            .enumerate()
            .min_by_key(|(_, v)| (v.0 - x).abs())
            .map_or(0, |(i, _)| i)
    }
    pub fn add(&mut self, x: i32, y: i32) -> usize {
        let i = self.points.partition_point(|p| p.0 < x);
        if self.points.get(i).is_none_or(|p| p.0 != x) {
            self.points.insert(i, (x, y));
            self.change(i, x, y);
        }
        i
    }
    pub fn remove(&mut self, i: usize) -> usize {
        if i > 0 && i + 1 < self.points.len() {
            self.points.remove(i);
            i - 1
        } else {
            i
        }
    }
    pub fn change(&mut self, i: usize, x: i32, y: i32) {
        let (lo, hi) = self.xlim(i);
        self.points[i] = (x.clamp(lo, hi), y);
        // This node is authoritative. Only move neighbors it would cross.
        for point in self.points[..i].iter_mut().rev() {
            if point.1 <= y {
                break;
            }
            point.1 = y;
        }
        for point in &mut self.points[i + 1..] {
            if point.1 >= y {
                break;
            }
            point.1 = y;
        }
    }
    pub fn xlim(&self, i: usize) -> (i32, i32) {
        let p = &self.points;
        if i == 0 || i + 1 == p.len() {
            (p[i].0, p[i].0)
        } else {
            (p[i - 1].0 + 1, p[i + 1].0 - 1)
        }
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    // The sparse handles are UI controls. A captured reference preserves driver
    // bins between handles, including offsets with fractional MHz.
    pub source: Option<std::sync::Arc<Capture>>,
    pub stock: bool,
    pub v: [i32; 6],
    pub mode: usize,
    pub lines: [Line; 2],
}
impl Draft {
    pub fn serialize(&self) -> String {
        let mut s = format!("{}{} ", if self.stock { "stock " } else { "" }, self.mode);
        for v in self.v {
            s.push_str(&format!("{v} "))
        }
        for l in &self.lines {
            s.push_str(&format!("{} ", l.points.len()));
            for (x, y) in &l.points {
                s.push_str(&format!("{x} {y} "))
            }
        }
        s
    }
    pub fn parse(s: &str) -> Option<Self> {
        let stock = s.starts_with("stock ");
        let mut it = s.strip_prefix("stock ").unwrap_or(s).split_whitespace();
        let mut num = || it.next()?.parse::<i32>().ok();
        let mode = num()? as usize;
        if mode > 2 {
            return None;
        }
        let mut v = [0; 6];
        for a in &mut v {
            *a = num()?
        }
        let mut line = |allow_empty: bool| {
            let n = num()?;
            if !(2..=160).contains(&n) && !(allow_empty && n == 0) {
                return None;
            }
            let mut p = vec![];
            let mut prev = 0;
            for _ in 0..n {
                let x = num()?;
                let y = num()?;
                if x <= prev || x > 1500 || !(0..=4500).contains(&y) {
                    return None;
                }
                if p.last().is_some_and(|&(_, height)| y < height) {
                    return None;
                }
                p.push((x, y));
                prev = x;
            }
            Some(Line { points: p })
        };
        let lines = [line(true)?, line(false)?];
        if it.next().is_some() {
            return None;
        }
        Some(Self {
            source: None,
            stock,
            v,
            mode,
            lines,
        })
    }
    pub fn fan_value(&self, temp: i32) -> i32 {
        let v = if self.mode == 2 {
            self.lines[1].at(temp)
        } else {
            self.v[FAN]
        };
        v.max(if temp >= 78 {
            100
        } else if temp >= 70 {
            75
        } else if temp >= 60 {
            55
        } else {
            0
        })
    }
}
#[derive(Clone, PartialEq)]
pub struct Stock {
    pub raw: Vec<(i32, i32)>,
    pub handles: Line,
}
#[derive(Clone)]
pub struct Board {
    pub stock: Option<Stock>,
    pub uuid: String,
    pub name: String,
    pub driver: String,
    pub bounds: [(i32, i32); 6],
    pub initial: Draft,
    pub watts: i32,
    pub power: i32,
    pub base: Vec<(i32, i32)>,
    pub offsets: Vec<i32>,
    pub fans: usize,
    pub signature: String,
    pub table: Box<[i32; 2312]>,
    pub layout: Layout,
    pub caps: Capabilities,
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Capture {
    pub uuid: String,
    pub driver: String,
    pub raw: Vec<(i32, i32)>,
    pub offsets: Vec<i32>,
    pub core: i32,
    #[serde(skip)]
    pub handles: Line,
}
impl Capture {
    pub fn from_board(b: &Board) -> Self {
        Self {
            uuid: b.uuid.clone(),
            driver: b.driver.clone(),
            raw: b.base.clone(),
            offsets: b.offsets.clone(),
            core: b.initial.v[CORE],
            handles: b.initial.lines[0].clone(),
        }
    }
    pub fn prepare(&mut self, b: &Board) -> Fallible<()> {
        if self.uuid != b.uuid || self.driver != b.driver {
            return Err("Captured curve requires the original GPU and driver".into());
        }
        if self.raw.len() != b.base.len()
            || self.offsets.len() != b.offsets.len()
            || !self.raw.iter().map(|p| p.0).eq(b.base.iter().map(|p| p.0))
            || self.raw.windows(2).any(|w| w[0].1 > w[1].1)
            || self.raw.iter().any(|p| !(100..=4000).contains(&p.1))
            || self
                .offsets
                .iter()
                .any(|v| !(-1000 * b.layout.units()..=1000 * b.layout.units()).contains(v))
            || !(-400..=250).contains(&self.core)
        {
            return Err("Invalid captured driver curve".into());
        }
        if self.raw.is_empty() {
            return Ok(());
        }
        self.handles = reduce(&self.raw);
        for p in &mut self.handles.points {
            p.1 -= self.core;
        }
        Ok(())
    }
}

fn reduce(raw: &[(i32, i32)]) -> Line {
    // Keep the driver trace unchanged. Handles edit the difference from this sparse envelope.
    let mut p = vec![raw[0], raw[raw.len() - 1]];
    loop {
        let l = Line { points: p.clone() };
        let Some(&(x, y)) = raw
            .iter()
            .filter(|(x, _)| p.iter().all(|a| (a.0 - x).abs() >= 21))
            .max_by_key(|(x, y)| (l.at(*x) - y).abs())
        else {
            break;
        };
        if (l.at(x) - y).abs() < 36 || p.len() >= 12 {
            break;
        }
        p.insert(p.partition_point(|a| a.0 < x), (x, y))
    }
    for &a in raw {
        if p.iter().all(|b| (a.0 - b.0).abs() >= 52) {
            p.insert(p.partition_point(|b| b.0 < a.0), a)
        }
    }
    Line { points: p }
}
// V3 separates operating and stock pairs. Require exact agreement with V1.
impl Stock {
    fn read(c: &Card, layout: Layout, base: &[(i32, i32)]) -> Option<Self> {
        let mut data = vec![0i32; 26 + 255 * 87];
        let header = (3 << 16) | 0x15B0C;
        data[0] = header;
        data[1..9].copy_from_slice(&layout.mask);
        // SAFETY: V3 has a versioned 0x15B0C-byte buffer with 255 records.
        unsafe { c.api(0x21537AD4, &mut data) }.ok()?;
        if data[0] != header || data[1..9] != layout.mask || data[9] != 1 {
            return None;
        }
        let mut raw = Vec::with_capacity(base.len());
        for (i, &(x, y)) in base.iter().enumerate() {
            let k = 26 + i * 87;
            let mhz = data[k + 3] / layout.units();
            if data[k] != 0
                || data[k + 1] / layout.units() != y
                || data[k + 2] / 1000 != x
                || data[k + 4] != data[k + 2]
                || !(120..=3300).contains(&mhz)
                || raw.last().is_some_and(|&(_, prev)| prev > mhz)
            {
                return None;
            }
            raw.push((x, mhz));
        }
        Some(Self {
            handles: reduce(&raw),
            raw,
        })
    }
}

fn power_bounds([current, default, min, max]: [i32; 4]) -> Option<(i32, i32, i32)> {
    if min < 1000
        || max > 2_000_000
        || !(min..=max).contains(&current)
        || !(min..=max).contains(&default)
    {
        return None;
    }
    let value = (current * 100 + default / 2) / default;
    let lo = (min * 100 + default - 1) / default;
    let hi = max * 100 / default;
    ((lo..=hi).contains(&value) && lo < hi).then_some((value, lo, hi))
}

impl Board {
    pub fn support_summary(&self) -> String {
        let c = self.caps;
        let curve = if c.curve {
            format!(
                "{} points, stock reference {}",
                self.layout.count,
                self.stock.is_some()
            )
        } else {
            c.curve_reason.into()
        };
        let fan = if c.fan {
            format!("{} fans", self.fans)
        } else {
            c.fan_reason.into()
        };
        format!(
            "Architecture 0x{:X} · V/F: {curve}\nCore offset {} · Memory offset {} · Power limit {} · Voltage boost {}\nFan control: {fan}",
            self.layout.arch, c.core, c.memory, c.power, c.boost
        )
    }

    pub fn read(c: &Card) -> Fallible<Self> {
        c.require_tuning()?;
        let sample = c.sample();
        if sample.val[3].is_none() {
            return Err("Temperature sensor unavailable. Monitoring only.".into());
        }
        let voltage_sensor = sample.val[2].is_some();
        let arch = crate::curve_layout::architecture(c).unwrap_or(0);
        let curve = if voltage_sensor {
            Snapshot::read(c, arch)
        } else {
            Err("Voltage sensor unavailable.")
        };
        let mut caps = Capabilities {
            voltage_sensor,
            curve: curve.is_ok(),
            curve_reason: curve.as_ref().err().copied().unwrap_or(""),
            ..Default::default()
        };
        let Snapshot {
            layout,
            base,
            offsets,
            table,
        } = curve.unwrap_or_else(|_| Snapshot {
            layout: Layout {
                arch,
                ..Default::default()
            },
            base: Vec::new(),
            offsets: Vec::new(),
            table: Box::new([0; 2312]),
        });
        let mut bounds = [(0, 0); 6];
        let mut values = [0; 6];
        bounds[TEMP] = (55, 83);
        values[TEMP] = 83;

        // Global P0 setters cannot preserve an unknown per-point tune.
        // Never fall back to them on a malformed or unrecognized private table.
        let global = voltage_sensor
            && matches!(arch, 0x110 | 0x120)
            && c.has_ml(b"nvmlDeviceSetClockOffsets\0");
        let clock_range = |domain| {
            c.clocks(domain)
                .ok()
                .and_then(|r| crate::clock_offsets::range(r, domain))
        };
        if caps.curve {
            let units = layout.units();
            let off = offsets[0];
            if off % units == 0
                && offsets.iter().all(|&o| o == off)
                && (-400..=250).contains(&(off / units))
            {
                values[CORE] = off / units;
            }
            bounds[CORE] = (values[CORE], values[CORE]);
            if let Some((_, lo, hi)) = clock_range(0)
                && (lo..=hi).contains(&values[CORE])
            {
                bounds[CORE] = (lo, hi);
            }
            caps.core = bounds[CORE].0 != bounds[CORE].1;
        } else if global && let Some((v, lo, hi)) = clock_range(0) {
            values[CORE] = v;
            bounds[CORE] = (lo, hi);
            caps.core = lo < hi;
        }
        if let Some((v, lo, hi)) = clock_range(2) {
            // A nonzero public offset with a different private value is ambiguous.
            let private = layout.memory_pair.map(|i| table[delta(i)] / 1000);
            if let Some(mem) = private
                .filter(|&m| (v == 0 || v == m) && (lo..=hi).contains(&m))
                .or_else(|| global.then_some(v))
            {
                values[MEM] = mem;
                bounds[MEM] = (lo, hi);
                caps.memory = lo < hi;
            }
        }
        let mut power = 0;
        let mut watts = 0;
        if c.has_ml(b"nvmlDeviceSetPowerManagementLimit\0")
            && let Ok(range) = c.power()
            && let Some((v, lo, hi)) = power_bounds(range)
        {
            power = range[0];
            watts = range[1];
            values[POWER] = v;
            bounds[POWER] = (lo, hi);
            caps.power = true;
        }

        // Only a known automatic policy has a reliable fan rollback path.
        let mut fans = 0;
        let mut lo = 30;
        caps.fan_reason = "Driver fan control unavailable.";
        if let Some((min, max, policies)) = c.fan_probe()? {
            fans = policies.len();
            if policies.iter().any(|f| f.0 != 0) {
                return Err("Set all GPU fans to Auto, then reopen Ion to enable tuning.".into());
            }
            if (0..=50).contains(&min)
                && max == 100
                && (1..=8).contains(&policies.len())
                && c.has_ml(b"nvmlDeviceSetFanSpeed_v2\0")
                && c.has_ml(b"nvmlDeviceSetDefaultFanSpeed_v2\0")
            {
                caps.fan = true;
                caps.fan_reason = "";
                // Never request a stopped fan even if firmware allows zero RPM.
                lo = if min == 0 { 30 } else { min };
            }
        }
        values[FAN] = lo.max(45);
        bounds[FAN] = if caps.fan {
            (lo, 100)
        } else {
            (values[FAN], values[FAN])
        };

        // Boost is a separate private operation. Keep it restricted to the
        // original, verified Blackwell layout. Never request it for a curve edit.
        if caps.curve
            && let Ok(v) = c.read::<10>(0x9DF23CA1, 1, None)
            && v[0] == 0x10028
            && (0..=100).contains(&v[1])
        {
            caps.boost_readable = true;
            values[VOLT] = v[1];
            caps.boost = arch == 0x1b0
                && layout.count == 127
                && layout.memory_pair == Some(130)
                && c.has_api(0xB9306D9B);
            bounds[VOLT] = if caps.boost { (0, 100) } else { (v[1], v[1]) };
        }
        if !(caps.curve || caps.core || caps.memory || caps.power || caps.fan) {
            return Err(format!(
                "{} No verified tuning controls. Monitoring only.",
                caps.curve_reason
            ));
        }
        let mut line = if caps.curve {
            reduce(&base)
        } else {
            Line::default()
        };
        for p in &mut line.points {
            p.1 -= values[CORE];
        }
        let initial = Draft {
            source: None,
            stock: false,
            v: values,
            mode: 0,
            lines: [
                line,
                Line {
                    points: vec![
                        (30, lo),
                        (45, lo.max(38)),
                        (55, lo.max(48)),
                        (65, 62),
                        (75, 82),
                        (85, 100),
                    ],
                },
            ],
        };
        let stock = if caps.curve {
            Stock::read(c, layout, &base)
        } else {
            None
        };
        let signature = format!(
            "{}:{}:{layout:?}:{caps:?}:{bounds:?}:{values:?}:{watts}:{power}:{fans}:{base:?}:{}",
            c.uuid,
            c.driver,
            crate::guard::key(&table)
        );
        let b = Self {
            stock,
            uuid: c.uuid.clone(),
            name: c.name.clone(),
            driver: c.driver.clone(),
            bounds,
            initial,
            watts,
            power,
            base,
            offsets,
            fans,
            signature,
            table,
            layout,
            caps,
        };
        b.validate(&b.initial)?;
        Ok(b)
    }
    /// Frequencies can move without a change to the programmed settings.
    /// Never use this distinction for a different card, grid or control table.
    pub(crate) fn same_controls(&self, fresh: &Board) -> Fallible<()> {
        if self.uuid != fresh.uuid || self.name != fresh.name || self.driver != fresh.driver {
            return Err("GPU or driver changed. Reopen Ion.".into());
        }
        if self.layout != fresh.layout
            || !self
                .base
                .iter()
                .map(|p| p.0)
                .eq(fresh.base.iter().map(|p| p.0))
        {
            return Err("Voltage points or driver layout changed. Reopen Ion.".into());
        }
        if self.table != fresh.table || self.offsets != fresh.offsets {
            return Err("GPU offsets changed. Check other tuners and reopen Ion.".into());
        }
        if self.power != fresh.power || self.watts != fresh.watts {
            return Err("GPU power limit changed. Reopen Ion.".into());
        }
        if self.fans != fresh.fans
            || self.caps != fresh.caps
            || self.bounds != fresh.bounds
            || self.initial.v != fresh.initial.v
            || self.initial.mode != fresh.initial.mode
            || self.initial.lines[1] != fresh.initial.lines[1]
            || self.initial.stock != fresh.initial.stock
            || self.initial.source != fresh.initial.source
            || (self.base == fresh.base && self.initial.lines[0] != fresh.initial.lines[0])
        {
            return Err("GPU controls or limits changed. Reopen Ion.".into());
        }
        Ok(())
    }
    /// Preflight a manual trial on a fresh snapshot. The guard still checks
    /// that exact snapshot again after Windows grants access.
    pub fn review_draft(&self, fresh: &Board, d: &Draft) -> Fallible<Draft> {
        self.same_controls(fresh)?;
        if d.stock && self.stock != fresh.stock {
            return Err("Stock curve changed or unavailable. Reopen Ion.".into());
        }

        let requested = self.plan(d)?;
        // Loaded profiles retain their own reference even when the editor's
        // opening readings and the current GPU match. Compare against that
        // reference too. Never treat a saved hardware offset as mere drift.
        let saved = if let Some(c) = &d.source {
            let mut capture = (**c).clone();
            capture.prepare(fresh)?;
            Some(capture)
        } else if d.stock {
            let stock = self.stock.as_ref().ok_or("Missing stock reference")?;
            Some(Capture {
                uuid: self.uuid.clone(),
                driver: self.driver.clone(),
                raw: stock.raw.clone(),
                handles: stock.handles.clone(),
                offsets: vec![0; self.base.len()],
                core: 0,
            })
        } else {
            None
        };
        let refresh = saved.as_ref().map_or(self.base != fresh.base, |c| {
            c.raw != fresh.base && c.core == fresh.initial.v[CORE] && c.offsets == fresh.offsets
        });
        let candidate = if refresh {
            if let Some(c) = saved {
                let mut prior = self.clone();
                prior.base = c.raw;
                prior.initial.lines[0] = c.handles;
                let mut plain = d.clone();
                plain.source = None;
                plain.stock = false;
                if prior.plan(&plain)? != requested {
                    return Err("Saved curve does not match its reference.".into());
                }
                prior.refresh_manual(fresh, &plain)?
            } else {
                self.refresh_manual(fresh, d)?
            }
        } else {
            d.clone()
        };
        // Recreate the guard's view. A refreshed plan is calculated once for
        // manual review, never recalculated after approval or at sign-in.
        let (reference, expected) = if refresh {
            (fresh, fresh.plan(&candidate)?)
        } else {
            (self, requested)
        };
        let reviewed = crate::storage::unpack(&crate::storage::pack(&candidate)?, fresh)?;
        if (reviewed.stock || reviewed.source.is_some())
            && let Some((_, &(mv, _))) = fresh.base.iter().enumerate().find(|&(i, &(x, y))| {
                expected[delta(i)] == fresh.table[delta(i)]
                    && fresh.freq(&reviewed, x).abs_diff(y) > CURVE_TOLERANCE_MHZ as u32
            })
        {
            return Err(format!(
                "Profile uses different GPU offsets at {mv} mV. Reset to Opening settings and edit the current curve."
            ));
        }
        if reviewed.serialize() != candidate.serialize()
            || fresh.plan(&reviewed)? != expected
            || self
                .base
                .iter()
                .any(|&(x, _)| reference.freq(&candidate, x) != fresh.freq(&reviewed, x))
        {
            return Err("The draft no longer matches the driver. Reopen Ion.".into());
        }
        Ok(reviewed)
    }
    fn refresh_manual(&self, fresh: &Board, d: &Draft) -> Fallible<Draft> {
        // Pure power, fan, memory and global core edits carry no absolute
        // V/F targets. Never turn a change in readings into an offset write.
        if d.lines[0] == self.initial.lines[0] {
            let mut refreshed = d.clone();
            refreshed.lines[0] = fresh.initial.lines[0].clone();
            if fresh.plan(&refreshed)? != self.plan(d)? {
                return Err("Clock offsets changed during refresh. Review the draft.".into());
            }
            return Ok(refreshed);
        }
        let global = d.v[CORE] - self.initial.v[CORE];
        // A flattened tail can cross the old curve. The crossing is still
        // pinned, even if its original delta was zero.
        let pinned = self
            .plateau(d)
            .map(|i| d.lines[0].points[i].0)
            .filter(|&start| {
                self.base
                    .iter()
                    .any(|&(x, y)| x >= start && self.freq(d, x) != y + global)
            });
        // A ramp between a moving, unedited endpoint and a pinned endpoint
        // needs new intermediate samples. Keep every untouched raw bin intact.
        let mut handles = d.clone();
        for (x, y) in &mut handles.lines[0].points {
            let i = self
                .base
                .binary_search_by_key(x, |p| p.0)
                .map_err(|_| "Voltage point changed")?;
            if *y + d.v[CORE] == self.base[i].1 + global && pinned.is_none_or(|start| *x < start) {
                *y = fresh.base[i].1 - fresh.initial.v[CORE];
            }
        }
        fresh.validate(&handles)?;
        let targets: Vec<_> = self
            .base
            .iter()
            .zip(&fresh.base)
            .map(|(&(x, old), &(_, now))| {
                let goal = self.freq(d, x);
                let edited = goal != old + global || pinned.is_some_and(|start| x >= start);
                (
                    x,
                    if edited {
                        fresh.freq(&handles, x)
                    } else {
                        now + global
                    },
                )
            })
            .collect();
        fresh.fit_driver_targets(&handles, &targets)
    }
    pub fn freq(&self, d: &Draft, x: i32) -> i32 {
        let p = &d.lines[0].points;
        let j = p.partition_point(|p| p.0 < x);
        if j < p.len() && p[j].0 == x {
            return p[j].1 + d.v[CORE];
        }
        let (source, handles) = match &self.stock {
            Some(stock) if d.stock => (&stock.raw, &stock.handles),
            _ => match &d.source {
                Some(c) => (&c.raw, &c.handles),
                None => (&self.base, &self.initial.lines[0]),
            },
        };
        let raw = source
            .binary_search_by_key(&x, |a| a.0)
            .ok()
            .map(|i| source[i].1);
        // Interpolate edits as deltas over the original driver steps. A deliberate
        // flat segment or removal instead replaces the intervening bends.
        if j > 0
            && j < p.len()
            && let Some(y) = raw
        {
            let (l, a) = p[j - 1];
            let (r, b) = p[j];
            let base = |x| {
                source
                    .binary_search_by_key(&x, |v| v.0)
                    .ok()
                    .map(|i| source[i].1)
            };
            if let (Some(yl), Some(yr)) = (base(l), base(r)) {
                let dl = a - yl + d.v[CORE];

                if handles.points.windows(2).any(|q| q == &p[j - 1..=j]) {
                    return y + dl;
                }
                // A handle moved along a plateau should not turn the driver
                // step leading into it into a long linear ramp. Removing a
                // genuine interior bend still makes a straight segment.
                if a != b
                    && yr > yl
                    && !handles.points.iter().any(|&(mv, _)| {
                        mv > l && mv < r && base(mv).is_none_or(|y| y != yl && y != yr)
                    })
                {
                    // Map the original monotone rise to the edited interval. A
                    // linear delta can introduce dips across equal driver bins.
                    return a
                        + d.v[CORE]
                        + ((y - yl) as f64 * (b - a) as f64 / (yr - yl) as f64).round() as i32;
                }
            }
        }
        d.lines[0].at(x) + d.v[CORE]
    }
    pub fn curve_change(&self, d: &Draft) -> Option<(usize, i32, i32)> {
        let mut changes = self.base.iter().filter_map(|&(x, old)| {
            let delta = self.freq(d, x) - old;
            (delta != 0).then_some((x, delta))
        });
        let (mut mv, mut largest) = changes.next()?;
        let mut count = 1;
        for (x, delta) in changes {
            count += 1;
            if delta.abs() > largest.abs() {
                (mv, largest) = (x, delta);
            }
        }
        Some((count, mv, largest))
    }
    pub fn validate(&self, d: &Draft) -> Fallible<()> {
        if d.stock && d.source.is_some() {
            return Err("Conflicting curve references".into());
        }
        if d.stock && self.stock.is_none() {
            return Err("Driver stock curve unavailable".into());
        }
        if d.mode > 2
            || d.v
                .iter()
                .zip(self.bounds)
                .any(|(v, (l, h))| !(l..=h).contains(v))
        {
            return Err("Control outside driver limits".into());
        }
        for i in 0..6 {
            if !self.caps.control(i) && d.v[i] != self.initial.v[i] {
                return Err(format!("{} unavailable", NAMES[i]));
            }
        }
        if d.mode != 0 && !self.caps.fan {
            return Err(self.caps.fan_reason.into());
        }
        if !self.caps.fan && d.lines[1] != self.initial.lines[1] {
            return Err("Fan curve unavailable".into());
        }
        for (i, l) in d.lines.iter().enumerate() {
            if i == 0 && !self.caps.curve {
                if !l.points.is_empty() || d.stock || !self.base.is_empty() {
                    return Err("Voltage curve unavailable".into());
                }
                continue;
            }
            if i == 1 && !self.caps.fan {
                continue;
            }
            let p = &l.points;
            let b = &self.initial.lines[i].points;
            if p.len() < 2
                || b.len() < 2
                || p.len() > 160
                || p[0].0 != b[0].0
                || p.last().unwrap().0 != b.last().unwrap().0
                || p.windows(2).any(|a| a[0].0 >= a[1].0 || a[0].1 > a[1].1)
                || p.iter().any(|(x, y)| {
                    if i == 0 {
                        self.base.binary_search_by_key(x, |a| a.0).is_err()
                            || !(60..=4100).contains(y)
                    } else {
                        !(self.bounds[FAN].0..=100).contains(y)
                    }
                })
            {
                return Err("Invalid curve points".into());
            }
        }
        Ok(())
    }
    pub fn plan(&self, d: &Draft) -> Fallible<Box<[i32; 2312]>> {
        self.validate(d)?;
        if let Some(c) = &d.source
            && (c.raw.len() != self.base.len() || c.offsets.len() != self.base.len())
        {
            return Err("Invalid captured driver curve".into());
        }
        let mut t = self.table.clone();
        t[1..9].copy_from_slice(&self.layout.mask);
        let mut last = 0;
        for (i, &(x, old)) in self.base.iter().enumerate() {
            let y = self.freq(d, x);
            let (origin, prior) = if d.stock {
                (self.stock.as_ref().unwrap().raw[i].1, 0)
            } else if let Some(c) = &d.source {
                (c.raw[i].1, c.offsets[i])
            } else {
                (old, self.offsets[i])
            };
            let delta = y - origin;
            let units = self.layout.units();
            let offset = prior + delta * units;
            if delta != 0
                && (!(120..=3300).contains(&y)
                    || !(-500..=250).contains(&delta)
                    || !(-1000 * units..=1000 * units).contains(&offset)
                    || (offset > 350 * units && offset > prior))
            {
                return Err(format!("Outside Ion limits at {x} mV. Reduce the change."));
            }
            if y < last {
                return Err(format!("Curve drops at {x} mV. Raise or flatten it."));
            }
            last = y;
            t[crate::curve_layout::delta(i)] = offset;
        }
        if d.v[MEM] != self.initial.v[MEM] && self.caps.curve {
            let first = self
                .layout
                .memory_pair
                .ok_or("No verified memory clock slots")?;
            for i in first..first + 2 {
                t[delta(i)] = d.v[MEM] * 1000
            }
        }
        Ok(t)
    }
    pub fn clean_start(&self) -> bool {
        self.caps.curve
            && self.caps.fan
            && self.caps.memory
            && self.caps.power
            && self.caps.boost_readable
            && self.stock.is_some()
            && self.offsets.iter().all(|v| *v == 0)
            && self.initial.v[MEM] == 0
            && self.initial.v[VOLT] == 0
            && self.power == self.watts
    }
    pub fn mw(&self, d: &Draft) -> i32 {
        if d.v[POWER] == self.initial.v[POWER] {
            self.power
        } else {
            self.watts * d.v[POWER] / 100
        }
    }
}
