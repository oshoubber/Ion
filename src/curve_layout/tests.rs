use super::*;

// Synthetic V1 buffers. Keep offsets and version words independent of the
// decoder so an off-by-one in a wire record cannot move the fixture with it.
struct Tables {
    info: [i32; 1547],
    status: [i32; 1802],
    control: Box<Table>,
}

impl Tables {
    fn core(count: usize, units: i32) -> Self {
        let mut data = Self {
            info: [0; 1547],
            status: [0; 1802],
            control: Box::new([0; 2312]),
        };
        data.info[0] = 0x1182c;
        data.status[0] = 0x11c28;
        data.control[0] = 0x12420;
        for i in 0..count {
            data.toggle(i);
            data.info[18 + i * 6] = 1;
            data.status[18 + i * 7] = (800 + i as i32 * 7) * units;
            data.status[19 + i * 7] = (450 + i as i32 * 3) * 1000;
            data.control[22 + i * 9] = (i as i32 - 40) * units + 17;
        }
        data
    }

    fn toggle(&mut self, i: usize) {
        let word = 1 + i / 32;
        self.info[word] ^= 1 << (i % 32);
        self.status[word] = self.info[word];
        self.control[word] = self.info[word];
    }

    fn with_tail(mut self, first: usize, kinds: &[i32]) -> Self {
        for (n, &kind) in kinds.iter().enumerate() {
            let i = first + n;
            self.toggle(i);
            self.info[17 + i * 6] = kind;
            self.status[17 + i * 7] = kind;
            self.control[17 + i * 9] = kind;
            self.status[18 + i * 7] = 14_001_000;
            self.control[22 + i * 9] = 123_000;
        }
        self
    }

    fn parse(self, arch: i32) -> Result<Snapshot, &'static str> {
        Snapshot::parse(arch, &self.info, &self.status, self.control)
    }
}

#[test]
fn core_count_comes_from_the_driver_and_units_come_from_the_architecture() {
    for (arch, count, units) in [
        (0x130, 80, 2000),
        (0x160, 96, 1000),
        (0x170, 127, 1000),
        (0x190, 128, 1000),
        (0x1b0, 127, 1000),
        (0x170, 255, 1000),
    ] {
        let mut data = Tables::core(count, units);
        data.control[22] = -1000 * units;
        let snap = data.parse(arch).unwrap();
        assert_eq!(snap.layout.count, count);
        assert_eq!(snap.layout.units(), units);
        assert_eq!(snap.base.len(), count);
        assert_eq!(snap.base[0], (450, 800));
        assert_eq!(snap.base[1], (453, 807));
        assert_eq!(snap.offsets.len(), count);
        assert_eq!(snap.offsets[0], -1000 * units);
        assert_eq!(snap.offsets[1], -39 * units + 17);
        assert_eq!(snap.layout.memory_pair, None);
    }
}

#[test]
fn rejects_unknown_units_and_raw_offsets_outside_the_architecture_limit() {
    for arch in [0, 0x120, 0x140, 0x1c0] {
        assert_eq!(Tables::core(80, 1000).parse(arch).err(), Some(UNITS));
    }
    for (arch, units) in [(0x130, 2000), (0x170, 1000)] {
        for sign in [-1, 1] {
            let mut data = Tables::core(80, units);
            data.control[22 + 79 * 9] = sign * (1000 * units + 1);
            assert!(data.parse(arch).is_err());
        }
    }
}

#[test]
fn rejects_mismatched_versions_masks_and_domain_tags() {
    let cases: &[fn(&mut Tables)] = &[
        |d| d.info[0] += 1,
        |d| d.status[0] += 1,
        |d| d.control[0] += 1,
        |d| d.info[1] ^= 2,
        |d| d.status[1] ^= 2,
        |d| d.control[1] ^= 2,
        |d| d.toggle(255), // padding bit, outside the 255 records
        |d| d.toggle(0),
        |d| d.toggle(31),
        |d| d.toggle(32),
        |d| d.info[17 + 6] = 1,
        |d| d.status[17 + 7] = 1,
        |d| d.control[17 + 9] = 1,
        |d| d.info[18 + 6] = 0,
        |d| d.info[18 + 6] = 2,
    ];
    for (case, mutate) in cases.iter().enumerate() {
        let mut data = Tables::core(80, 1000);
        mutate(&mut data);
        assert!(data.parse(0x170).is_err(), "accepted invalid case {case}");
    }
}

#[test]
fn rejects_ambiguous_domains_and_collapsed_or_unordered_curves() {
    for count in [0, 1, 7] {
        assert!(Tables::core(count, 1000).parse(0x170).is_err());
    }
    for kinds in [&[0][..], &[1, 2]] {
        let data = Tables::core(80, 1000).with_tail(80, kinds);
        assert!(data.parse(0x170).is_err());
    }
    let mut data = Tables::core(80, 1000).with_tail(80, &[1, 0]);
    data.info[18 + 81 * 6] = 1; // a second core run after a non-core slot
    assert!(data.parse(0x170).is_err());
    let mut data = Tables::core(80, 1000);
    data.status[19 + 7] = data.status[19] + 1; // duplicate displayed millivolts
    assert!(data.parse(0x170).is_err());
    let mut data = Tables::core(80, 1000);
    data.status[18 + 7] = data.status[18] - 1000;
    assert!(data.parse(0x170).is_err());
    let mut data = Tables::core(80, 1000);
    for i in 0..80 {
        data.status[18 + i * 7] = 900_000;
    }
    assert!(data.parse(0x170).is_err());
}

#[test]
fn memory_writes_require_a_verified_pair_and_preserve_the_original_table() {
    const TAIL: &[i32] = &[1, 1, 1, 0, 0];
    for count in [96, 127, 128] {
        let data = Tables::core(count, 1000).with_tail(count, TAIL);
        let original = data.control.clone();
        let snap = data.parse(0x1b0).unwrap();
        assert_eq!(snap.layout.memory_pair, Some(count + 3));
        assert_eq!(snap.table, original);
        assert_eq!(snap.base.len(), count);
    }
    let cases: &[fn(&mut Tables)] = &[
        |d| d.toggle(131),
        |d| d.toggle(129),
        |d| d.status[18 + 130 * 7] = 10_000_000,
        |d| d.control[22 + 131 * 9] += 1000,
        |d| {
            d.control[22 + 130 * 9] += 1;
            d.control[22 + 131 * 9] += 1;
        },
    ];
    for mutate in cases {
        let mut data = Tables::core(127, 1000).with_tail(127, TAIL);
        mutate(&mut data);
        let original = data.control.clone();
        let snap = data.parse(0x170).unwrap();
        assert_eq!(snap.layout.memory_pair, None);
        assert_eq!(snap.table, original);
    }
    let pascal = Tables::core(80, 2000).with_tail(80, TAIL);
    assert_eq!(pascal.parse(0x130).unwrap().layout.memory_pair, None);
}
