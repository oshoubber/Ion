use crate::model::*;

fn fixture() -> Board {
    let raw = vec![
        (450, 180),
        (700, 480),
        (870, 1537),
        (885, 1942),
        (890, 2332),
        (895, 2722),
        (925, 2722),
        (950, 2722),
        (1240, 2722),
    ];
    let initial = Draft {
        stock: false,
        v: [0, 0, 100, 83, 0, 50],
        mode: 0,
        lines: [
            Line {
                points: vec![raw[0], raw[1], raw[2], raw[5], raw[7], raw[8]],
            },
            Line {
                points: vec![(30, 30), (60, 55), (85, 100)],
            },
        ],
    };
    let mut table = Box::new([0; 2312]);
    table[0] = 74784;
    let offsets = vec![
        0, 0, 40469, 199425, 196617, 899807, 176955, -903088, -903088,
    ];
    for (i, v) in offsets.iter().enumerate() {
        table[22 + i * 9] = *v;
    }
    Board {
        stock: None,
        uuid: "fixture".into(),
        name: String::new(),
        driver: String::new(),
        bounds: [
            (-400, 250),
            (-1000, 2000),
            (70, 104),
            (55, 83),
            (0, 100),
            (30, 100),
        ],
        initial,
        watts: 575000,
        power: 575000,
        base: raw,
        offsets,
        fans: 2,
        signature: String::new(),
        table,
        mask: [0; 8],
        editable: true,
    }
}
#[test]
fn unmodified_driver_steps_are_bit_exact() {
    let b = fixture();
    assert_eq!(b.plan(&b.initial).unwrap(), b.table);
    for &(x, y) in &b.base {
        assert_eq!(b.freq(&b.initial, x), y);
    }
}
#[test]
fn preserve_bends_when_lowering_plateau() {
    let b = fixture();
    let mut d = b.initial.clone();
    for point in &mut d.lines[0].points[3..] {
        point.1 = 2700;
    }
    let p = b.plan(&d).unwrap();
    for i in 0..b.base.len() {
        let change = p[22 + i * 9] - b.offsets[i];
        assert!((-22000..=0).contains(&change));
        if i >= 5 {
            assert_eq!(change, -22000)
        }
        if i <= 2 {
            assert_eq!(change, 0)
        }
    }
}
#[test]
fn memory_leaves_core_and_reserved_words_alone() {
    let b = fixture();
    let mut d = b.initial.clone();
    d.v[MEM] = 500;
    let p = b.plan(&d).unwrap();
    for (i, x) in p.iter().enumerate() {
        assert_eq!(
            *x,
            if [22 + 130 * 9, 22 + 131 * 9].contains(&i) {
                500000
            } else {
                b.table[i]
            }
        )
    }
}
#[test]
fn invalid_settings_fail_closed() {
    let mut b = fixture();
    for i in 0..6 {
        for v in [i32::MAX, i32::MIN] {
            let mut d = b.initial.clone();
            d.v[i] = v;
            assert!(b.plan(&d).is_err());
        }
    }
    let mut d = b.initial.clone();
    d.lines[0].points[3].1 = 3400;
    assert!(b.plan(&d).is_err());
    d.lines[0].points[3] = (892, 2500);
    assert!(b.plan(&d).is_err());
    d.mode = 2;
    d.lines[0] = b.initial.lines[0].clone();
    d.lines[1].points[2].1 = 31;
    assert!(b.plan(&d).is_err());
    b.editable = false;
    assert!(b.plan(&b.initial).is_err());
}
#[test]
fn software_fan_floors_and_interpolation() {
    let mut d = fixture().initial;
    d.mode = 1;
    d.v[FAN] = 30;
    for (c, speed) in [(45, 30), (60, 55), (70, 75), (78, 100)] {
        assert_eq!(d.fan_value(c), speed)
    }
    d.mode = 2;
    assert_eq!(d.fan_value(42), 40);
    assert_eq!(d.fan_value(80), 100);
}
#[test]
fn profile_round_trip_and_strict_parse() {
    let d = fixture().initial;
    let s = d.serialize();
    assert_eq!(Draft::parse(&s), Some(d));
    for bad in [
        s.clone() + "2",
        "3 999".into(),
        s[..s.len() - 6].to_string(),
        s.replacen("450 ", "700 ", 1),
    ] {
        assert!(Draft::parse(&bad).is_none())
    }
}
#[test]
fn anchors_do_not_cross_or_lose_endpoints() {
    let mut l = fixture().initial.lines[1].clone();
    let orig = l.clone();
    l.remove(0);
    l.remove(2);
    assert_eq!(orig, l);
    let i = l.add(45, 35);
    l.change(i, 100, 50);
    assert_eq!(l.points[i], (59, 50));
    l.change(i, 0, 45);
    assert_eq!(l.points[i], (31, 45));
    l.remove(i);
    assert_eq!(orig, l);
}
#[test]
fn gpui_keyboard_routes_editor_shortcuts_and_tab() {
    assert_eq!(crate::vk("tab"), 9);
    assert_eq!(crate::vk("escape"), 27);
    assert_eq!(crate::vk("enter"), 13);
    assert_eq!(crate::vk("delete"), 46);
    assert_eq!(crate::vk("left"), 37);
    assert_eq!(crate::vk("up"), 38);
    assert_eq!(crate::vk("right"), 39);
    assert_eq!(crate::vk("down"), 40);
    assert_eq!(crate::vk("z"), 90);
    assert_eq!(crate::vk("5"), 53);
    assert_eq!(crate::vk("-"), 189);
    assert_eq!(crate::vk("unknown"), 0);
}
#[test]
fn stock_is_distinct_and_requires_driver_data() {
    let mut b = fixture();
    let mut d = b.initial.clone();
    assert_eq!(Draft::parse(&d.serialize()), Some(d.clone()));
    d.stock = true;
    assert!(b.plan(&d).is_err());
    let mut raw = b.base.clone();
    raw[5].1 = 2500;
    raw[8].1 = 3150;
    d.lines[0] = Line {
        points: raw.clone(),
    };
    b.stock = Some(Stock {
        raw,
        handles: d.lines[0].clone(),
    });
    assert_eq!(Draft::parse(&d.serialize()), Some(d.clone()));
    let mut expected = b.table.clone();
    for i in 0..b.base.len() {
        expected[22 + i * 9] = 0;
    }
    assert_eq!(b.plan(&d).unwrap(), expected);
    d.v[CORE] = 300;
    assert!(b.plan(&d).is_err());
}
#[test]
#[ignore = "Requires a local supported NVIDIA GPU, read only"]
fn read_stock() {
    let b = Board::read(&crate::gpu::Card::open().unwrap()).unwrap();
    let mut d = b.initial.clone();
    d.stock = true;
    d.v[CORE] = 0;
    d.lines[0] = b.stock.as_ref().unwrap().handles.clone();
    let t = b.plan(&d).unwrap();
    for i in 0..b.base.len() {
        assert_eq!(t[22 + i * 9], 0);
    }
    println!("{} validated stock points", b.base.len());
}

#[test]
fn propagates_only_over_crossed_neighbors() {
    let mut line = Line {
        points: vec![(1, 10), (2, 20), (3, 30), (4, 40), (5, 50)],
    };
    line.change(1, 2, 45);
    assert_eq!(line.points, [(1, 10), (2, 45), (3, 45), (4, 45), (5, 50)]);
    line.change(3, 4, 5);
    assert_eq!(line.points, [(1, 5), (2, 5), (3, 5), (4, 5), (5, 50)]);
    line.add(6, 3);
    assert!(line.points.iter().all(|p| p.1 == 3));
}
#[test]
fn every_hardware_slot_stays_ordered_even_on_plateaus() {
    let mut b = fixture();
    b.base[4].1 = b.base[3].1;
    for i in 0..b.initial.lines[0].points.len() {
        for y in (100..=3600).step_by(13) {
            let mut d = b.initial.clone();
            let x = d.lines[0].points[i].0;
            d.lines[0].change(i, x, y);
            assert!(b.base.iter().map(|p| b.freq(&d, p.0)).is_sorted());
            assert_eq!(b.freq(&d, x), y);
        }
    }
}
#[test]
fn bad_curves_cannot_enter_the_editor_via_saved_profiles() {
    let b = fixture();
    for i in 0..2 {
        let mut d = b.initial.clone();
        d.lines[i].points[1].1 = d.lines[i].points[0].1 - 1;
        assert!(Draft::parse(&d.serialize()).is_none());
        assert!(b.validate(&d).is_err());
    }
}
#[test]
fn mhz_drag_steps_keep_the_original_bin_and_work_both_ways() {
    use crate::app::snap_mhz;
    assert_eq!(snap_mhz(2722, 2722, 15), 2722);
    assert_eq!(snap_mhz(2722, 2729, 15), 2722);
    assert_eq!(snap_mhz(2722, 2730, 15), 2737);
    assert_eq!(snap_mhz(2722, 2714, 15), 2707);
    assert_eq!(snap_mhz(2722, 2714, 1), 2714);
}

#[test]
fn pointer_pace_is_uniform_across_the_window_and_returns_to_idle() {
    use std::time::{Duration, Instant};
    let t = Instant::now();
    let mut pace = crate::PointerPace::default();
    let active = Duration::from_secs_f64(1. / 240.);
    let ambient = Duration::from_secs_f64(1. / 60.);
    assert_eq!(pace.interval(240, false, t), ambient);
    for (i, position) in [(500, 400), (501, 230), (510, 94), (511, 32)]
        .into_iter()
        .enumerate()
    {
        let time = t + Duration::from_millis(200 * i as u64);
        pace.moved(position, time);
        assert_eq!(pace.interval(240, false, time), active);
    }
    let later = t + Duration::from_millis(1000);
    pace.moved((511, 32), later);
    assert_eq!(pace.interval(240, false, later), ambient);
    assert_eq!(pace.interval(240, true, later), active);
    pace.moved((513, 30), later);
    assert_eq!(
        pace.interval(144, false, later),
        Duration::from_secs_f64(1. / 144.)
    );
}

#[test]
#[ignore = "Uses the local NVIDIA reader and a temporary settings directory"]
fn editor_stock_undo_redo() {
    use crate::app::{App, Id};
    let mut a = App::new(Default::default());
    let b = Board::read(&crate::gpu::Card::open().unwrap()).unwrap();
    let original = b.initial.clone();
    a.board = Some(Box::new(b));
    a.edit = Some(crate::app::Edit {
        d: original.clone(),
        selected: [0, 0],
    });
    a.page = 0;
    a.action(Id::StockOverlay);
    assert!(a.show_stock);
    assert!(!a.dirty());
    a.action(Id::ResetStock);
    let reset = a.e().d.clone();
    assert!(reset.stock);
    assert_eq!(reset.lines[1], original.lines[1]);
    assert_eq!(reset.v[1..], original.v[1..]);
    a.key(crate::vk("z"), true, false);
    assert_eq!(a.e().d, original);
    a.key(crate::vk("Z"), true, true);
    assert_eq!(a.e().d, reset);
    a.action(Id::Reset);
    assert_eq!(a.e().d, original);
}
