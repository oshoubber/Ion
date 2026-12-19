use crate::gpu::{Card, Fallible};

pub const CORE: usize = 0;
pub const MEM: usize = 1;
pub const POWER: usize = 2;
pub const TEMP: usize = 3;
pub const VOLT: usize = 4;
pub const FAN: usize = 5;
pub const X: usize = 6;
pub const Y: usize = 7;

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
pub const N: usize = 127;
#[derive(Debug, Clone, PartialEq)]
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
        let mut line = || {
            let n = num()?;
            if !(2..=160).contains(&n) {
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
        let lines = [line()?, line()?];
        if it.next().is_some() {
            return None;
        }
        Some(Self {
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
#[derive(Clone)]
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
    pub mask: [i32; 8],
    pub editable: bool,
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
// V3 contains separate operating and base pairs. Reject any mismatch with
// the V1 snapshot. Subtracting tuning offsets is unreliable on flattened curves.
impl Stock {
    fn read(c: &Card, mask: &[i32; 8], base: &[(i32, i32)]) -> Option<Self> {
        if c.name != "NVIDIA GeForce RTX 5090" || *mask != [-1, -1, -1, -1, 15, 0, 0, 0] {
            return None;
        }
        let mut data = vec![0i32; 26 + 255 * 87];
        let header = (3 << 16) | 0x15B0C;
        data[0] = header;
        data[1..9].copy_from_slice(mask);
        unsafe { c.api(0x21537AD4, &mut data) }.ok()?;
        if data[0] != header || data[1..9] != *mask || data[9] != 1 {
            return None;
        }
        let mut raw = Vec::with_capacity(N);
        for (i, &(x, y)) in base.iter().enumerate() {
            let k = 26 + i * 87;
            let mhz = data[k + 3] / 1000;
            if data[k] != 0
                || data[k + 1] / 1000 != y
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
impl Board {
    // Read only the display curve. The guard still owns the original snapshot
    // and independently checks the complete table before allowing a trial.
    pub fn current(c: &Card, mask: &[i32; 8]) -> Fallible<Vec<(i32, i32)>> {
        let mut m = [0; 1547];
        m[1..9].copy_from_slice(mask);
        let v = c.read::<1802>(0x21537AD4, 1, Some(&m))?;
        (0..N)
            .map(|i| {
                let b = 17 + i * 7;
                let (x, y) = (v[b + 2] / 1000, v[b + 1] / 1000);
                if v[b] == 0 && (300..=1300).contains(&x) && (100..=4000).contains(&y) {
                    Ok((x, y))
                } else {
                    Err("No current curve".into())
                }
            })
            .collect()
    }

    pub fn read(c: &Card) -> Fallible<Self> {
        let m = c.read::<1547>(0x507B4B59, 1, None)?;
        let v = c.read::<1802>(0x21537AD4, 1, Some(&m))?;
        let t = c.read::<2312>(0x23F1B133, 1, Some(&m))?;
        let mut base = vec![];
        let mut offsets = vec![];
        let mask: [i32; 8] = m[1..9].try_into().unwrap();
        let mut prev = 0;
        for i in 0..N {
            let b = 17 + i * 7;
            let x = v[b + 2] / 1000;
            let y = v[b + 1] / 1000;
            let off = t[22 + i * 9];
            if v[b] != 0
                || t[17 + i * 9] != 0
                || !(300..=1300).contains(&x)
                || x <= prev
                || base.last().is_some_and(|&(_, height)| y < height)
                || !(100..=4000).contains(&y)
                || !(-1_000_000..=1_000_000).contains(&off)
            {
                return Err("Unrecognized driver curve".into());
            }
            base.push((x, y));
            offsets.push(off);
            prev = x;
        }
        let [power, watts, min, max] = c.power()?;
        if !(1000..=2000000).contains(&watts)
            || min < 1000
            || max > 2000000
            || !(min..=max).contains(&power)
        {
            return Err("Invalid power range".into());
        }
        let (lo, hi, fans) = c.fans()?;
        if !(1..=50).contains(&lo) || hi != 100 {
            return Err("Unrecognized fan range".into());
        }
        let boost = c
            .read::<10>(0x9DF23CA1, 1, None)
            .ok()
            .map(|v| v[1])
            .filter(|v| (0..=100).contains(v));
        let uniform = offsets.iter().all(|v| *v == offsets[0]) && offsets[0] % 1000 == 0;
        let core = if uniform { offsets[0] / 1000 } else { 0 };
        let mem = c.clocks(2)?;
        let a = t[22 + 130 * 9];
        let b = t[22 + 131 * 9];
        // On this driver Afterburner's memory changes are in the last two table slots.
        let memory = if a == b && a != 0 { a / 1000 } else { mem[3] };
        let editable = c.name == "NVIDIA GeForce RTX 5090"
            && mask == [-1, -1, -1, -1, 15, 0, 0, 0]
            && v[17 + 127 * 7] == 1
            && (127..130).all(|i| t[17 + i * 9] == 1)
            && (130..132).all(|i| t[17 + i * 9] == 0 && v[18 + i * 7] > 10_000_000)
            && a == b
            && a % 1000 == 0
            && (mem[3] == 0 || mem[3] == memory)
            && fans.iter().all(|f| f.0 == 0)
            && base.iter().any(|p| p.1 > 1500);
        let mut bounds = [
            (-400, 250),
            (-1000, 2000),
            ((min * 100 + watts - 1) / watts, max * 100 / watts),
            (55, 83),
            (0, if boost.is_some() { 100 } else { 0 }),
            (lo, hi),
        ];
        bounds[MEM].0 = bounds[MEM].0.max(mem[4]);
        bounds[MEM].1 = bounds[MEM].1.min(mem[5]);
        let mut line = reduce(&base);
        for p in &mut line.points {
            p.1 -= core
        }
        let initial = Draft {
            stock: false,
            v: [
                core,
                memory,
                (power * 100 + watts / 2) / watts,
                83,
                boost.unwrap_or(0),
                lo.max(45),
            ],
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
        if initial
            .v
            .iter()
            .zip(bounds)
            .any(|(v, (l, h))| l > h || !(l..=h).contains(v))
        {
            return Err("Current settings outside Ion's editing range".into());
        }
        let signature = format!(
            "{}:{}:{}:{}:{}:{}:{}:{}",
            c.uuid,
            c.driver,
            power,
            a,
            mem[3],
            boost.unwrap_or(-1),
            fans.len(),
            offsets
                .iter()
                .map(i32::to_string)
                .collect::<Vec<_>>()
                .join(",")
        );
        Ok(Self {
            stock: Stock::read(c, &mask, &base),
            uuid: c.uuid.clone(),
            name: c.name.clone(),
            driver: c.driver.clone(),
            bounds,
            initial,
            watts,
            power,
            base,
            offsets,
            fans: fans.len(),
            signature,
            table: Box::new(t),
            mask,
            editable,
        })
    }
    pub fn freq(&self, d: &Draft, x: i32) -> i32 {
        let p = &d.lines[0].points;
        let j = p.partition_point(|p| p.0 < x);
        if j < p.len() && p[j].0 == x {
            return p[j].1 + d.v[CORE];
        }
        let (source, handles) = match &self.stock {
            Some(stock) if d.stock => (&stock.raw, &stock.handles),
            _ => (&self.base, &self.initial.lines[0]),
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
                if a != b && yr > yl && !handles.points.iter().any(|v| v.0 > l && v.0 < r) {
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
    pub fn validate(&self, d: &Draft) -> Fallible<()> {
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
        for (i, l) in d.lines.iter().enumerate() {
            let p = &l.points;
            let b = &self.initial.lines[i].points;
            if p.len() < 2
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
        if !self.editable {
            return Err("Unverified adapter layout or manual fans in another app".into());
        }
        let mut t = self.table.clone();
        t[1..9].copy_from_slice(&self.mask);
        let mut last = 0;
        for (i, &(x, old)) in self.base.iter().enumerate() {
            let y = self.freq(d, x);
            let (origin, prior) = if d.stock {
                (self.stock.as_ref().unwrap().raw[i].1, 0)
            } else {
                (old, self.offsets[i])
            };
            let delta = y - origin;
            let offset = prior + delta * 1000;
            if delta != 0
                && (!(120..=3300).contains(&y)
                    || !(-500..=250).contains(&delta)
                    || !(-1_000_000..=1_000_000).contains(&offset)
                    || (offset > 350000 && offset > self.offsets[i]))
            {
                return Err(format!("Outside Ion limits at {x} mV. Reduce the change."));
            }
            if y < last {
                return Err(format!("Curve drops at {x} mV. Raise or flatten it."));
            }
            last = y;
            t[22 + i * 9] = offset;
        }
        if d.v[MEM] != self.initial.v[MEM] {
            for i in 130..132 {
                t[22 + i * 9] = d.v[MEM] * 1000
            }
        }
        Ok(t)
    }
    pub fn mw(&self, d: &Draft) -> i32 {
        if d.v[POWER] == self.initial.v[POWER] {
            self.power
        } else {
            self.watts * d.v[POWER] / 100
        }
    }
}
