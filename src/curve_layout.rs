//! NVIDIA V1: the three tables share slot indices, but not record sizes.
//! Never infer the end of the core domain from the card's product name.
use crate::gpu::{Card, Fallible};

pub const SLOTS: usize = 255;
pub type Table = [i32; 2312];
pub const fn delta(i: usize) -> usize {
    22 + i * 9
}
pub const fn tag(i: usize) -> usize {
    17 + i * 9
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    pub arch: i32,
    pub mask: [i32; 8],
    pub count: usize,
    pub memory_pair: Option<usize>,
}

pub struct Snapshot {
    pub layout: Layout,
    pub base: Vec<(i32, i32)>,
    pub offsets: Vec<i32>,
    pub table: Box<Table>,
}

const INVALID: &str = "Unrecognized voltage curve layout.";
const UNAVAILABLE: &str = "Driver curve unavailable.";
const UNITS: &str = "Unknown curve frequency units.";

pub fn architecture(c: &Card) -> Option<i32> {
    c.read::<4>(0xD8265D24, 2, None)
        .ok()
        .filter(|a| a[0] == 0x20010)
        .map(|a| a[1])
}

// Pascal reports both graphics frequencies and offsets in half-kHz.
// Do not extrapolate this private ABI to unknown architectures.
fn scale(arch: i32) -> Option<i32> {
    match arch {
        0x130 => Some(2000),
        0x160 | 0x170 | 0x190 | 0x1b0 => Some(1000),
        _ => None,
    }
}
impl Layout {
    pub fn units(self) -> i32 {
        scale(self.arch).expect("validated NVIDIA layout")
    }
    fn points(self, v: &[i32; 1802]) -> Result<Vec<(i32, i32)>, &'static str> {
        if v[0] != 0x10000 + 1802 * 4 || v[1..9] != self.mask {
            return Err(INVALID);
        }
        let mut points = Vec::with_capacity(self.count);
        for i in 0..self.count {
            let j = 17 + i * 7;
            let xy = (v[j + 2] / 1000, v[j + 1] / self.units());
            if v[j] != 0
                || !(300..=1300).contains(&xy.0)
                || !(100..=4000).contains(&xy.1)
                || points.last().is_some_and(|&(x, y)| x >= xy.0 || y > xy.1)
            {
                return Err(INVALID);
            }
            points.push(xy);
        }
        Ok(points)
    }
    pub fn current(self, c: &Card) -> Fallible<Vec<(i32, i32)>> {
        let mut request = [0; 9];
        request[1..].copy_from_slice(&self.mask);
        let v = c.read::<1802>(0x21537AD4, 1, Some(&request))?;
        self.points(&v).map_err(String::from)
    }
}

impl Snapshot {
    pub fn read(c: &Card, arch: i32) -> Result<Self, &'static str> {
        scale(arch).ok_or(UNITS)?;
        let m = c
            .read::<1547>(0x507B4B59, 1, None)
            .map_err(|_| UNAVAILABLE)?;
        let v = c
            .read::<1802>(0x21537AD4, 1, Some(&m))
            .map_err(|_| UNAVAILABLE)?;
        let t = c
            .read::<2312>(0x23F1B133, 1, Some(&m))
            .map_err(|_| UNAVAILABLE)?;
        let snapshot = Self::parse(arch, &m, &v, Box::new(t))?;
        let peak = snapshot.base.last().unwrap().1;
        if peak <= 1500 && c.max_graphics_clock().is_none_or(|rated| peak < rated) {
            return Err("Curve below rated clocks. Reopen Ion.");
        }
        if !c.has_api(0x0733E009) {
            return Err("Driver curve is read-only.");
        }
        Ok(snapshot)
    }

    fn parse(
        arch: i32,
        m: &[i32; 1547],
        v: &[i32; 1802],
        table: Box<Table>,
    ) -> Result<Self, &'static str> {
        let units = scale(arch).ok_or(UNITS)?;
        let mask: [i32; 8] = m[1..9].try_into().unwrap();
        if m[0] != 0x10000 + 1547 * 4
            || table[0] != 0x10000 + 2312 * 4
            || table[1..9] != mask
            || mask[7] < 0
        {
            return Err(INVALID);
        }
        let active = |i: usize| (mask[i / 32] as u32) & (1 << (i % 32)) != 0;
        let mut offsets = Vec::new();
        let mut tail = Vec::new();
        for i in 0..SLOTS {
            if !active(i) {
                continue;
            }
            let kind = m[17 + i * 6];
            let voltage_based = m[18 + i * 6] & 0xff;
            if kind != v[17 + i * 7] || kind != table[tag(i)] {
                return Err(INVALID);
            }
            match (kind, voltage_based) {
                (0, 1) if i == offsets.len() => {
                    let off = table[delta(i)];
                    if !(-1000 * units..=1000 * units).contains(&off) {
                        return Err(INVALID);
                    }
                    offsets.push(off);
                }
                (0 | 1, 0) => tail.push((i, kind)),
                _ => return Err(INVALID),
            }
        }
        let count = offsets.len();
        if count < 8 || (!tail.is_empty() && tail[0] != (count, 1)) {
            return Err(INVALID);
        }
        // Memory deltas are writable only on the independently recognized
        // two-slot layout. Other non-core entries must survive byte for byte.
        let memory_pair = (units == 1000
            && tail
                == [
                    (count, 1),
                    (count + 1, 1),
                    (count + 2, 1),
                    (count + 3, 0),
                    (count + 4, 0),
                ]
            && (count + 3..count + 5).all(|i| v[18 + i * 7] > 10_000_000)
            && table[delta(count + 3)] == table[delta(count + 4)]
            && table[delta(count + 3)] % 1000 == 0)
            .then_some(count + 3);
        let layout = Layout {
            arch,
            mask,
            count,
            memory_pair,
        };
        let base = layout.points(v)?;
        if base.last().unwrap().1 < 700 || base.first().unwrap().1 == base.last().unwrap().1 {
            return Err("Curve not ready. Reopen Ion.");
        }
        Ok(Self {
            layout,
            base,
            offsets,
            table,
        })
    }
}

#[cfg(test)]
mod tests;
