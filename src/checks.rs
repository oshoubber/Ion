use crate::model::*;

pub(crate) fn fixture() -> Board {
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
        source: None,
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
        layout: crate::curve_layout::Layout {
            arch: 0x1b0,
            mask: [0; 8],
            count: 9,
            memory_pair: Some(130),
        },
        caps: Capabilities {
            curve: true,
            core: true,
            memory: true,
            boost: true,
            power: true,
            fan: true,
            voltage_sensor: true,
            boost_readable: true,
            ..Default::default()
        },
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

fn shifted_curve(b: &Board, mhz: i32) -> Board {
    let mut fresh = b.clone();
    for point in &mut fresh.base {
        point.1 += mhz;
    }
    let mut capture = Capture::from_board(&fresh);
    capture.prepare(&fresh).unwrap();
    fresh.initial.lines[0] = capture.handles;
    fresh
}

#[test]
fn review_refreshes_unedited_clocks_and_preserves_the_exact_manual_targets() {
    let mut b = shifted_curve(&fixture(), 0);
    b.layout.arch = 0x170;
    b.layout.memory_pair = None;
    b.caps.memory = false;
    b.caps.fan = false;
    b.caps.boost = false;
    let mut d = b.initial.clone();
    let i = d.lines[0].nearest(895);
    d.lines[0].change(i, 895, 2707);
    let original = b.plan(&d).unwrap();
    assert_ne!(original, b.table);
    assert_eq!(b.review_draft(&b, &d).unwrap(), d);
    for drift in [-15, 15, 30, 45] {
        let fresh = shifted_curve(&b, drift);
        let reviewed = b.review_draft(&fresh, &d).unwrap();
        assert!(d.source.is_none());
        assert!(reviewed.source.is_none());
        let wire = crate::storage::pack(&reviewed).unwrap();
        let decoded = crate::storage::unpack(&wire, &fresh).unwrap();
        assert_eq!(decoded, reviewed);
        let plan = fresh.plan(&decoded).unwrap();
        for (i, &(x, old)) in b.base.iter().enumerate() {
            let target = b.freq(&d, x);
            let expected = fresh.freq(&decoded, x);
            if target == old {
                assert_eq!(expected, old + drift);
            } else if x == 895 {
                assert_eq!(expected, 2707);
            }
            assert_eq!(
                plan[22 + 9 * i],
                b.offsets[i] + (expected - old - drift) * 1000
            );
        }
    }
    // A lower fresh reference would exceed this fixture's already high offset.
    assert!(b.review_draft(&shifted_curve(&b, -30), &d).is_err());
    let mut power = b.initial.clone();
    power.v[POWER] = 90;
    let fresh = shifted_curve(&b, 60);
    let reviewed = b.review_draft(&fresh, &power).unwrap();
    assert_eq!(reviewed.lines[0], fresh.initial.lines[0]);
    assert_eq!(fresh.plan(&reviewed).unwrap(), b.table);
    assert_eq!(fresh.mw(&reviewed), b.mw(&power));
}

#[test]
fn ampere_refresh_keeps_the_875_mv_plateau_and_untouched_raw_offsets() {
    let mut b = fixture();
    b.layout.arch = 0x170;
    b.layout.memory_pair = None;
    b.caps.memory = false;
    b.caps.boost = false;
    b.layout.count = 127;
    b.base = (0..127)
        .map(|i| {
            (
                450 + i * 25 / 4,
                if i < 68 {
                    240 + i * 22
                } else {
                    1770 + (i - 68) * 3
                },
            )
        })
        .collect();
    b.offsets = vec![127; 127];
    for i in 0..127 {
        b.table[22 + 9 * i] = 127;
    }
    let b = shifted_curve(&b, 0);
    let mut d = b.initial.clone();
    let i = d.lines[0].add(875, 1905);
    for p in &mut d.lines[0].points[i..] {
        p.1 = 1905;
    }
    for shift in [-45, 30, 60] {
        let fresh = shifted_curve(&b, shift);
        let candidate = b.review_draft(&fresh, &d).unwrap();
        // Save, quit and reopen on a new frequency reference. The 606 mV
        // point is unedited. Loading must not silently program an offset there.
        let mut captured = d.clone();
        captured.source = Some(std::sync::Arc::new(Capture::from_board(&b)));
        let file = format!(
            "ION2 {}\n{}",
            b.uuid,
            crate::storage::pack(&captured).unwrap()
        );
        let loaded = crate::storage::decode_profile(&file, &fresh).unwrap();
        assert_eq!(loaded, captured);
        let refreshed = fresh.review_draft(&fresh, &loaded).unwrap();
        assert_eq!(refreshed, candidate);
        assert_eq!(fresh.base[25].0, 606);
        assert_eq!(fresh.freq(&refreshed, 606), fresh.base[25].1);
        assert_eq!(fresh.plan(&refreshed).unwrap()[22 + 25 * 9], 127);
        let guarded =
            crate::storage::unpack(&crate::storage::pack(&refreshed).unwrap(), &fresh).unwrap();
        assert_eq!(guarded, refreshed);
        assert_eq!(
            fresh.plan(&guarded).unwrap(),
            fresh.plan(&candidate).unwrap()
        );
        let reviewed = crate::app::Reviewed {
            board: Box::new(fresh.clone()),
            original: loaded,
            draft: refreshed,
        };
        assert!(reviewed.refreshed(&fresh));
        assert_eq!(reviewed.increased_offset(&fresh).is_some(), shift < 0);
        assert_eq!(
            crate::storage::decode_profile(&file, &fresh).unwrap(),
            captured
        );
        let review = crate::app::Reviewed {
            board: Box::new(fresh.clone()),
            original: d.clone(),
            draft: candidate.clone(),
        };
        assert_eq!(review.increased_offset(&b).is_some(), shift < 0);
        let plan = fresh.plan(&candidate).unwrap();
        for (i, &(x, y)) in b.base.iter().enumerate() {
            if x >= 875 {
                assert_eq!(fresh.freq(&candidate, x), 1905);
                assert_eq!(plan[22 + 9 * i], 127 + (1905 - y - shift) * 1000);
            } else if b.freq(&d, x) == y {
                assert_eq!(plan[22 + 9 * i], 127);
            }
        }
        assert_eq!(candidate.v, d.v);
        assert_eq!(candidate.lines[1], d.lines[1]);
        let mut core = b.initial.clone();
        core.v[CORE] = -30;
        let candidate = b.review_draft(&fresh, &core).unwrap();
        assert_eq!(fresh.plan(&candidate).unwrap(), b.plan(&core).unwrap());
    }
    assert!(b.review_draft(&shifted_curve(&b, -135), &d).is_err());
}

#[test]
fn protected_profile_refreshes_only_when_reference_and_live_offsets_match() {
    let b = shifted_curve(&fixture(), 0);
    let mut saved = b.initial.clone();
    saved.source = Some(std::sync::Arc::new(Capture::from_board(&b)));
    saved.v[POWER] = 90;
    let fresh = shifted_curve(&b, 30);
    for opening in [&b, &fresh] {
        let refreshed = opening.review_draft(&fresh, &saved).unwrap();
        assert_eq!(fresh.plan(&refreshed).unwrap(), b.table);
        assert_eq!(refreshed.v[POWER], 90);
        assert_eq!(refreshed.lines[0], fresh.initial.lines[0]);
    }
    let mut tampered = saved.clone();
    std::sync::Arc::make_mut(tampered.source.as_mut().unwrap())
        .driver
        .push('x');
    assert!(fresh.review_draft(&fresh, &tampered).is_err());
    let mut mismatched = fresh.clone();
    mismatched.offsets[4] += 1;
    mismatched.table[22 + 4 * 9] += 1;
    assert!(fresh.review_draft(&mismatched, &saved).is_err());
    assert!(mismatched.review_draft(&mismatched, &saved).is_err());
    let mut stock = fresh.clone();
    stock.offsets.fill(0);
    for i in 0..stock.layout.count {
        stock.table[22 + i * 9] = 0;
    }
    stock.stock = Some(Stock {
        raw: b.base.clone(),
        handles: b.initial.lines[0].clone(),
    });
    let mut reset = b.initial.clone();
    reset.stock = true;
    reset.v[POWER] = 90;
    let candidate = stock.review_draft(&stock, &reset).unwrap();
    assert_eq!(stock.plan(&candidate).unwrap(), stock.table);
    assert_eq!(candidate.lines[0], stock.initial.lines[0]);
    assert_eq!(candidate.v[POWER], 90);
}

fn low_clock_readback() -> (Board, crate::app::Edit, crate::guard::CurveReport) {
    let mut b = fixture();
    b.base = vec![
        (695, 180),
        (700, 480),
        (710, 480),
        (715, 480),
        (725, 480),
        (750, 480),
        (770, 480),
        (790, 480),
        (795, 517),
    ];
    b.initial.lines[0].points = vec![b.base[0], b.base[4], b.base[7], b.base[8]];
    let mut d = b.initial.clone();
    d.lines[0].change(1, 725, 419);
    assert_eq!(b.freq(&d, 770), 461);
    let report = crate::guard::CurveReport {
        reads: 4,
        repeated: true,
        points: b
            .base
            .iter()
            .map(|&(x, old)| {
                let goal = b.freq(&d, x);
                (
                    x,
                    old,
                    goal,
                    if (700..=770).contains(&x) { 420 } else { old },
                )
            })
            .collect(),
    };
    (
        b,
        crate::app::Edit {
            d,
            selected: [1, 0],
            samples: vec![],
        },
        report,
    )
}

#[test]
fn readback_only_previews_repeated_lower_values_for_edited_clocks() {
    let (b, edit, mut report) = low_clock_readback();
    let p = b.readback_preview(&edit, &report).unwrap();
    assert_eq!(p.comparison, (770, 461, 420));
    for &(x, old) in &b.base {
        let y = b.freq(&p.edit.d, x);
        let goal = b.freq(&edit.d, x);
        assert!(y <= goal);
        if goal == old {
            assert_eq!(y, old);
        }
    }
    assert_eq!(p.edit.d.v, edit.d.v);
    assert_eq!(p.edit.d.lines[1], edit.d.lines[1]);
    assert_eq!(b.freq(&p.edit.d, 770), 420);
    assert_eq!(b.freq(&p.edit.d, 725), 419);
    assert_eq!(b.freq(&p.edit.d, 790), 480);
    report.repeated = false;
    assert!(b.readback_preview(&edit, &report).is_none());
    report.repeated = true;
    report.points[6].3 = 480;
    assert!(b.readback_preview(&edit, &report).is_none());
    report.points[6].3 = 485;
    assert!(b.readback_preview(&edit, &report).is_none());
    report.points[6].3 = 420;
    report.points[6].0 = 771;
    assert!(b.readback_preview(&edit, &report).is_none());
}

#[test]
#[ignore = "Uses an isolated editor with a read-only GPU monitor"]
fn restored_readback_is_a_cancelable_undoable_preview_only() {
    use crate::app::{App, Id, Modal};
    let mut a = App::new(Default::default(), crate::storage::Prefs([false; 4]));
    let (b, edit, report) = low_clock_readback();
    let original = edit.d.clone();
    a.board = Some(Box::new(b));
    a.edit = Some(edit);
    a.modal = Some(Modal::Trial);
    a.session = Some(crate::guard::Session::failed_for_test(&format!(
        "curve-report {}\nVerifying · V/F at 770 mV · requested 461 MHz, driver reported 420 MHz. · Original settings retained or restored",
        serde_json::to_string(&report).unwrap()
    )));
    a.tick();
    assert!(a.modal == Some(Modal::TrialError) && a.session.is_none());
    assert!(
        a.gpu_report()
            .contains("770 mV · prior 480 · requested 461 · reported 420")
    );
    assert_eq!(a.e().d, original);
    a.action(Id::PreviewReadback);
    assert!(a.panel_out && a.curve_preview.is_some());
    a.modal = None;
    a.panel_out = false;
    assert_eq!(a.e().d, original);
    a.action(Id::UseCurve);
    assert_eq!(a.b().freq(&a.e().d, 770), 420);
    a.key(90, true, false);
    assert_eq!(a.e().d, original);
    assert!(a.session.is_none());
}

#[test]
fn review_rejects_changed_hardware_controls_and_untouched_table_words() {
    let b = fixture();
    let mut d = b.initial.clone();
    d.lines[0].points[3].1 -= 15;
    let reject = |change: fn(&mut Board)| {
        let mut fresh = b.clone();
        change(&mut fresh);
        assert!(b.review_draft(&fresh, &d).is_err());
    };
    reject(|b| b.uuid.push('x'));
    reject(|b| b.driver.push('x'));
    reject(|b| b.layout.mask[0] ^= 1);
    reject(|b| b.layout.memory_pair = None);
    reject(|b| b.table[1] ^= 1);
    reject(|b| b.table[2311] += 1);
    reject(|b| b.offsets[0] += 1);
    reject(|b| b.base[4].0 += 1);
    reject(|b| b.base[4].1 = 3000);
    reject(|b| b.power -= 1);
    reject(|b| b.watts -= 1);
    reject(|b| b.fans -= 1);
    reject(|b| b.caps.fan = false);
    reject(|b| b.bounds[POWER].0 += 1);
    reject(|b| b.initial.v[POWER] -= 1);
    reject(|b| b.initial.lines[1].points[1].1 += 1);
}

#[test]
fn review_requires_the_stock_reference_when_used() {
    let mut b = fixture();
    b.stock = Some(Stock {
        raw: b.base.clone(),
        handles: b.initial.lines[0].clone(),
    });
    let mut stock = b.initial.clone();
    stock.stock = true;
    assert_eq!(b.review_draft(&b, &stock).unwrap(), stock);
    let mut fresh = b.clone();
    fresh.stock.as_mut().unwrap().raw[4].1 += 1;
    assert!(b.review_draft(&fresh, &stock).is_err());
    fresh.stock = None;
    assert!(b.review_draft(&fresh, &stock).is_err());
    assert_eq!(b.review_draft(&fresh, &b.initial).unwrap(), b.initial);
}

#[test]
fn moving_a_low_clock_handle_preserves_the_preceding_driver_step() {
    let mut b = fixture();
    b.base = vec![
        (695, 180),
        (700, 480),
        (710, 480),
        (715, 480),
        (720, 480),
        (725, 480),
        (735, 480),
        (790, 480),
        (795, 517),
    ];
    b.initial.lines[0].points = vec![b.base[0], b.base[4], b.base[7], b.base[8]];
    let mut draft = b.initial.clone();
    draft.lines[0].change(1, 725, 434);
    let plan = b.plan(&draft).unwrap();
    for (i, &(x, old)) in b.base.iter().enumerate() {
        let y = b.freq(&draft, x);
        assert!((old - 46..=old).contains(&y), "{x} mV requested {y} MHz");
        assert_eq!(plan[22 + i * 9], b.offsets[i] + (y - old) * 1000);
    }
    assert_eq!(b.freq(&draft, 700), 434);
    assert_eq!(b.freq(&draft, 725), 434);
    assert_eq!(b.curve_change(&draft), Some((6, 700, -46)));
    draft.lines[0].change(1, 725, 480);
    assert_eq!(b.curve_change(&draft), None);
    assert_eq!(b.plan(&draft).unwrap(), b.table);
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
    b.caps.curve = false;
    assert!(b.plan(&b.initial).is_err());
}
#[test]
fn curve_only_does_not_need_fan_writes_or_memory_support() {
    let mut b = fixture();
    b.name = "NVIDIA GeForce RTX 3080".into();
    b.layout.arch = 0x170;
    b.layout.memory_pair = None;
    b.caps.memory = false;
    b.caps.fan = false;
    b.caps.boost = false;
    let mut d = b.initial.clone();
    d.lines[0].points[3].1 -= 15;
    let plan = b.plan(&d).unwrap();
    assert_ne!(&plan, &b.table);
    assert_eq!(plan[22 + 130 * 9], b.table[22 + 130 * 9]);
    d.mode = 1;
    assert!(b.plan(&d).is_err());
    d.mode = 0;
    d.v[MEM] = 15;
    assert!(b.plan(&d).is_err());
}
#[test]
fn public_controls_have_no_private_table_writes() {
    let mut b = fixture();
    b.layout = Default::default();
    b.caps = Capabilities {
        power: true,
        fan: true,
        ..Default::default()
    };
    b.base.clear();
    b.offsets.clear();
    b.initial.lines[0] = Line::default();
    let mut d = b.initial.clone();
    d.v[POWER] = 90;
    d.mode = 1;
    assert_eq!(b.plan(&d).unwrap(), b.table);
    assert_eq!(Draft::parse(&d.serialize()), Some(d.clone()));
    assert!(!b.clean_start());
    let saved = crate::storage::pack(&d).unwrap();
    assert_eq!(crate::storage::unpack(&saved, &b).unwrap(), d);
    let mut capture = Capture::from_board(&b);
    assert!(capture.prepare(&b).is_ok());
    d.v[CORE] = 15;
    assert!(b.plan(&d).is_err());
    d.v[CORE] = 0;
    d.lines[0] = fixture().initial.lines[0].clone();
    assert!(b.plan(&d).is_err());
}

#[test]
fn dynamic_memory_pair_does_not_overwrite_fixed_5090_indices() {
    let mut b = fixture();
    b.layout.arch = 0x170;
    b.layout.memory_pair = Some(99);
    b.table[22 + 130 * 9] = 7023;
    b.table[22 + 131 * 9] = 457;
    let mut draft = b.initial.clone();
    draft.v[MEM] = 250;
    let plan = b.plan(&draft).unwrap();
    let mut expected = b.table.clone();
    expected[22 + 99 * 9] = 250000;
    expected[22 + 100 * 9] = 250000;
    assert_eq!(plan, expected);
}

#[test]
fn support_report_excludes_hardware_identifiers_and_tuning_values() {
    let mut b = fixture();
    b.uuid = "unique-board-id".into();
    b.signature = "sensitive-snapshot".into();
    let summary = b.support_summary();
    assert!(!summary.contains(&b.uuid) && !summary.contains(&b.signature));
    assert!(!summary.contains("2722"));
    assert!(summary.contains("9 points"));
}

#[test]
fn capture_rejects_changed_slot_counts_and_voltage_mapping() {
    let b = fixture();
    let mut capture = Capture::from_board(&b);
    capture.prepare(&b).unwrap();
    capture.raw[2].0 += 1;
    assert!(capture.prepare(&b).is_err());
    capture.raw[2].0 -= 1;
    capture.offsets.pop();
    assert!(capture.prepare(&b).is_err());
}
#[test]
fn pascal_edits_use_half_khz_units_and_preserve_fractional_offsets() {
    let mut b = fixture();
    b.layout.arch = 0x130;
    let mut draft = b.initial.clone();
    draft.lines[0].points[3].1 -= 15;
    let plan = b.plan(&draft).unwrap();
    assert_eq!(plan[22 + 5 * 9], b.offsets[5] - 30000);
    assert_eq!(plan[22 + 2 * 9], b.offsets[2]);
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
    println!("{}", b.support_summary());
    assert_eq!(b.plan(&b.initial).unwrap(), b.table);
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
#[ignore = "Uses the local read-only NVIDIA monitor and an isolated test editor"]
fn failed_trial_preserves_draft_and_requires_an_explicit_dismissal() {
    use crate::app::{App, Edit, Id, Modal};
    let mut a = App::new(Default::default(), crate::storage::Prefs::read());
    let b = fixture();
    let mut d = b.initial.clone();
    d.lines[0].points[3].1 -= 15;
    a.edit = Some(Edit {
        d: d.clone(),
        selected: [3, 0],
        samples: vec![],
    });
    a.board = Some(Box::new(b));
    a.modal = Some(Modal::Trial);
    let detail = "Verifying · V/F at 725 mV · requested 434 MHz, driver reported 480 MHz. · Original settings retained or restored";
    a.session = Some(crate::guard::Session::failed_for_test(detail));
    assert!(a.tick());
    assert!(a.session.is_none() && a.modal == Some(Modal::TrialError));
    a.notice_time -= std::time::Duration::from_secs(30);
    a.tick();
    assert_eq!(a.action(Id::Apply), Id::None);
    assert_eq!(a.action(Id::CopySupport), Id::CopySupport);
    assert!(a.gpu_report().contains(detail));
    assert!(a.modal == Some(Modal::TrialError) && !a.panel_out);
    assert_eq!(a.e().d, d);
    assert_eq!(a.key(27, false, false), Id::None);
    assert!(a.panel_out && a.session.is_none());
    a.modal = Some(Modal::Trial);
    a.panel_out = false;
    a.exit_pending = true;
    a.session = Some(crate::guard::Session::failed_for_test(
        "Restore unverified. Check fans.",
    ));
    a.tick();
    assert!(a.restore_uncertain() && !a.exit_pending);
    a.modal = None;
    a.action(Id::Apply);
    assert!(a.modal == Some(Modal::TrialError) && a.session.is_none());
}
#[test]
#[ignore = "Uses the local NVIDIA reader and a temporary settings directory"]
fn editor_stock_undo_redo() {
    use crate::app::{App, Id};
    let mut a = App::new(Default::default(), crate::storage::Prefs::read());
    let b = Board::read(&crate::gpu::Card::open().unwrap()).unwrap();
    let original = b.initial.clone();
    a.board = Some(Box::new(b));
    a.edit = Some(crate::app::Edit {
        d: original.clone(),
        selected: [0, 0],
        samples: Vec::new(),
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

#[test]
fn slider_detents_and_limits() {
    use crate::{app::SliderScale, paint::r};
    let b = fixture();
    let track = r(30., 0., 320., 20.);
    for (i, default) in [(CORE, 0), (MEM, 0), (FAN, 45)] {
        let s = SliderScale::new(i, b.bounds[i]);
        assert_eq!(s.default, default);
        let x = s.x(track, default);
        for dx in [-6., 0., 6.] {
            assert_eq!(s.drag(track, x + dx), default);
        }
        assert_eq!(s.drag(track, 0.), s.lo);
        assert_eq!(s.drag(track, 999.), s.hi);
        assert_eq!(s.nudge(default, 1), default + 5);
        assert_eq!(s.nudge(default, -1), default - 5);
        assert_eq!(s.round(default + 3), default + 5);
        assert_eq!(s.round(default - 3), default - 5);
        for dx in 0..=320 {
            assert_eq!(s.drag(track, track.x + dx as f32) % 5, 0);
        }
    }
    let s = SliderScale::new(MEM, (-998, 1998));
    assert_eq!(s.nudge(-3, -1), -5);
    assert_eq!(s.nudge(-3, 1), 0);
    assert_eq!(s.nudge(-998, -1), -998);
    assert_eq!(s.nudge(1995, 1), 1998);
    for i in [POWER, TEMP, VOLT] {
        assert_eq!(SliderScale::new(i, b.bounds[i]).step, 1);
    }
}

#[test]
#[ignore = "Starts the read-only monitor in a temporary settings directory"]
fn slider_editing() {
    use crate::{
        app::{App, Edit, Hit, Id},
        paint::r,
    };
    let mut a = App::new(Default::default(), crate::storage::Prefs([false; 4]));
    let b = fixture();
    a.edit = Some(Edit {
        d: b.initial.clone(),
        selected: [0, 0],
        samples: Vec::new(),
    });
    a.board = Some(Box::new(b));
    a.page = 0;
    let track = r(10., 0., 300., 20.);
    a.tracks[MEM] = track;
    a.hits = vec![Hit {
        id: Id::Slider(MEM),
        b: track,
        label: String::new(),
        enabled: true,
    }];
    a.press(230., 10., false);
    a.release(230., 10.);
    assert_eq!(a.val(MEM), 1200);
    a.press(230., 10., false);
    a.motion(115., 10.);
    a.release(115., 10.);
    assert_eq!(a.val(MEM), 0);
    a.action(Id::Undo);
    assert_eq!(a.val(MEM), 1200);
    a.action(Id::Redo);
    assert_eq!(a.val(MEM), 0);
    a.motion(110., 10.);
    a.wheel(1.);
    assert_eq!(a.val(MEM), 5);
    a.press(230., 10., true);
    a.release(230., 10.);
    assert_eq!(a.val(MEM), 0);
    a.key(37, false, false);
    assert_eq!(a.val(MEM), -5);
    a.action(Id::SliderDefault(MEM));
    assert_eq!(a.val(MEM), 0);
    a.input = Some((FAN, "98".into(), false));
    a.key(13, false, false);
    assert_eq!(a.val(FAN), 100);
    a.action(Id::SliderDefault(FAN));
    assert_eq!(a.val(FAN), 45);
    assert_eq!(a.e().d.mode, 0);
}

#[test]
fn segment_keeps_endpoints_and_all_outside_bins() {
    let b = fixture();
    let mut d = b.initial.clone();
    d.v[CORE] = 15;
    for step in [1, 15] {
        for bend in -100..=100 {
            let out = b.segment(&d, 895, 700, bend, step).unwrap();
            assert_eq!(out, b.segment(&d, 700, 895, bend, step).unwrap());
            assert_eq!(out.v, d.v);
            assert_eq!(out.lines[1], d.lines[1]);
            assert_eq!(out.mode, d.mode);
            let mut last = 0;
            for &(x, _) in &b.base {
                let y = b.freq(&out, x);
                if x <= 700 || x >= 895 {
                    assert_eq!(y, b.freq(&d, x))
                }
                assert!(y >= last);
                last = y;
            }
            b.validate(&out).unwrap();
        }
    }
    let straight = b.segment(&d, 870, 895, 0, 1).unwrap();
    assert_eq!(b.freq(&straight, 885), 2263);
    assert!(b.plan(&straight).is_err());
    let later = b.segment(&d, 870, 895, -80, 1).unwrap();
    assert!(b.freq(&later, 885) < b.freq(&straight, 885));
    assert!(b.segment(&d, 895, 950, 0, 1).is_err());
    assert!(b.segment(&d, 870, 870, 0, 1).is_err());
    assert!(b.segment(&d, 700, 870, 0, 1).is_err());
}

#[test]
fn plateau_holds_clock_and_uses_driver_bins() {
    let b = fixture();
    let d = &b.initial;
    assert_eq!(b.plateau_step(d, 895, -1), Some(890));
    assert_eq!(b.plateau_step(d, 895, 1), Some(925));
    assert_eq!(b.plateau_step(d, 885, -1), None);
    assert_eq!(&b.move_plateau(d, 895).unwrap(), d);
    for invalid in [870, 893, 950] {
        assert!(b.move_plateau(d, invalid).is_err())
    }
    let out = b.move_plateau(d, 890).unwrap();
    assert_eq!(out.v, d.v);
    for &(x, y) in &b.base {
        if x <= 870 {
            assert_eq!(b.freq(&out, x), y)
        }
        if x >= 890 {
            assert_eq!(b.freq(&out, x), 2722)
        }
    }
    assert!(b.plan(&out).is_err());
    let mut rising = d.clone();
    rising.lines[0].points.last_mut().unwrap().1 += 15;
    assert!(b.plateau(&rising).is_none());
}

#[test]
#[ignore = "Uses an isolated editor and the read-only NVIDIA monitor"]
fn curve_tools_are_transactional() {
    use crate::{
        app::{App, Edit, Hit, Id},
        curve_tools::Tool,
        paint::r,
    };
    let mut a = App::new(Default::default(), crate::storage::Prefs([false; 4]));
    let b = fixture();
    let initial = b.initial.clone();
    a.board = Some(Box::new(b));
    a.edit = Some(Edit {
        d: initial.clone(),
        selected: [3, 0],
        samples: Vec::new(),
    });
    a.page = 0;
    a.tab = 0;
    a.step = 1;
    a.action(Id::CurveMenu);
    a.action(Id::MovePlateau);
    a.action(Id::ToolStep(-1));
    assert!(a.curve_preview.as_ref().unwrap().blocked.is_some());
    a.action(Id::UseCurve);
    assert_eq!(a.e().d, initial);
    a.key(27, false, false);
    assert!(a.curve_tool.is_none());
    a.action(Id::CurveMenu);
    a.action(Id::Shape);
    a.action(Id::Endpoint(4));
    assert_eq!(a.curve_tool, Some(Tool::Pick));
    a.zoom = 2.5;
    a.center = 868.;
    a.action(Id::Endpoint(2));
    assert!(a.curve_tool.is_none());
    assert!(a.curve_preview.is_none());
    assert_eq!((a.zoom, a.center), (2.5, 868.));
    let candidate = a.e().d.clone();
    assert_ne!(candidate, initial);
    assert!(!a.e().samples.is_empty());
    assert!(a.e().samples.iter().all(|x| (871..895).contains(x)));
    assert_eq!(a.undo.len(), 1);
    assert!(a.session.is_none());
    a.key(crate::vk("z"), true, false);
    assert_eq!(a.e().d, initial);
    assert!(a.e().samples.is_empty());
    assert!(a.undo.is_empty());
    a.action(Id::CurveMenu);
    a.action(Id::Shape);
    a.key(27, false, false);
    assert!(a.curve_tool.is_none());
    assert_eq!(a.e().d, initial);
    a.hits = vec![Hit {
        id: Id::Node(2),
        b: r(0., 0., 20., 20.),
        label: String::new(),
        enabled: true,
    }];
    a.hits.push(Hit {
        id: Id::Node(3),
        b: r(6., 0., 20., 20.),
        label: String::new(),
        enabled: true,
    });
    assert_eq!(a.hit(10., 10.), Id::Node(2));
    assert_eq!(a.hit(16., 10.), Id::Node(3));
    a.press_with_shift(10., 10., false, true);
    a.release(10., 10.);
    assert!(a.curve_tool.is_none());
    assert_eq!((a.zoom, a.center), (2.5, 868.));
    assert_eq!(a.e().d, candidate);
    assert_eq!(a.undo.len(), 1);
    assert_eq!(a.val(X), 895);
    assert_eq!(a.val(Y), 2722);
    a.action(Id::Undo);
    assert_eq!(a.e().d, initial);
    a.action(Id::Redo);
    assert_eq!(a.e().d, candidate);
    assert!(a.session.is_none());
    a.action(Id::Undo);
    a.board.as_mut().unwrap().caps.curve = false;
    a.action(Id::Shape);
    a.action(Id::Endpoint(2));
    assert_eq!(a.e().d, initial);
    assert!(a.undo.is_empty());
    a.action(Id::CancelCurve);
    a.tab = 1;
    a.action(Id::CurveMenu);
    assert!(a.curve_tool.is_none());
}

#[test]
fn shape_starts_near_the_existing_ramp_in_either_order() {
    let b = fixture();
    let k = b.initial_bend(&b.initial, 895, 870);
    assert!(k < -80);
    assert_eq!(k, b.initial_bend(&b.initial, 870, 895));
    assert_eq!(b.initial_bend(&b.initial, 895, 950), 0);
    for bend in [-90, -50, 0, 45, 100] {
        let curve = b.segment(&b.initial, 870, 895, bend, 1).unwrap();
        assert!((b.initial_bend(&curve, 895, 870) - bend).abs() <= 1);
    }
}

#[test]
fn smooth_ramp_after_flat_section_preserves_the_flat_clock_and_limits() {
    let mut b = fixture();
    b.base = vec![
        (450, 180),
        (720, 480),
        (725, 480),
        (735, 480),
        (740, 480),
        (745, 480),
        (750, 480),
        (760, 480),
        (765, 480),
        (770, 480),
        (775, 480),
        (785, 480),
        (790, 480),
        (795, 517),
        (800, 592),
        (810, 682),
        (815, 772),
        (820, 847),
        (825, 937),
        (835, 1027),
        (840, 1102),
        (845, 1192),
        (850, 1282),
        (860, 1357),
        (865, 1447),
        (870, 1537),
        (875, 1612),
        (885, 1942),
        (890, 2332),
        (895, 2722),
        (900, 2722),
        (1240, 2722),
    ];
    b.offsets = vec![40469; b.base.len()];
    b.offsets[1..11].copy_from_slice(&[
        292117, 289308, 283691, 280881, 278071, 275264, 269647, 266838, 264028, 261220,
    ]);
    b.offsets[27..30].copy_from_slice(&[199425, 196617, 899807]);
    for (i, v) in b.offsets.iter().enumerate() {
        b.table[22 + i * 9] = *v;
    }
    b.initial.lines[0].points = vec![
        (450, 180),
        (720, 480),
        (790, 480),
        (835, 1027),
        (870, 1537),
        (895, 2722),
        (1240, 2722),
    ];
    let original = &b.initial;
    let fit = b
        .segment(original, 720, 895, b.initial_bend(original, 720, 895), 1)
        .unwrap();
    assert_eq!(b.freq(&fit, 760), 597);
    assert!(b.plan(&fit).unwrap_err().contains("760 mV"));
    for step in [1, 15] {
        let out = b.smooth_segment(original, 720, 895, step).unwrap();
        assert_eq!(out, b.smooth_segment(original, 895, 720, step).unwrap());
        assert_ne!(out, *original);
        assert_eq!(out.v, original.v);
        assert_eq!(out.lines[1], original.lines[1]);
        let plan = b.plan(&out).unwrap();
        for (i, &(x, old)) in b.base.iter().enumerate() {
            let y = b.freq(&out, x);
            if x <= 790 || x >= 895 {
                assert_eq!(y, old);
                assert_eq!(plan[22 + i * 9], b.offsets[i]);
            }
            assert_eq!((y - old) % step, 0);
        }
    }
    // A valid short interval keeps its existing single-arc behavior.
    let short = b
        .segment(original, 870, 895, b.initial_bend(original, 870, 895), 1)
        .unwrap();
    assert_eq!(b.smooth_segment(original, 870, 895, 1).unwrap(), short);
}

#[test]
fn update_allows_saved_drafts_and_rechecks_changes() {
    use crate::app::{Edit, UpdateBlock};
    let board = fixture();
    let mut edit = Edit {
        d: board.initial.clone(),
        selected: [3, 0],
        samples: Vec::new(),
    };
    assert!(!edit.unsaved(&board.initial, std::iter::empty()));
    edit.d.lines[0].points[3].1 -= 15;
    let unsaved = edit.unsaved(&board.initial, std::iter::once(board.initial.clone()));
    assert_eq!(
        UpdateBlock::pending(false, false, unsaved),
        Some(UpdateBlock::Draft)
    );
    assert_eq!(
        UpdateBlock::pending(false, true, unsaved),
        Some(UpdateBlock::Capture)
    );
    assert_eq!(
        UpdateBlock::pending(true, false, unsaved),
        Some(UpdateBlock::Session)
    );

    // Round-trip the same on-disk format as Save, without touching user slots.
    let mut saved = edit.d.clone();
    saved.source = Some(std::sync::Arc::new(Capture::from_board(&board)));
    let profiles = [
        format!("ION1 {}\n{}", board.uuid, edit.d.serialize()),
        format!(
            "ION2 {}\n{}",
            board.uuid,
            crate::storage::pack(&saved).unwrap()
        ),
    ];
    for text in profiles {
        let loaded = crate::storage::decode_profile(&text, &board).unwrap();
        let unsaved = edit.unsaved(&board.initial, std::iter::once(loaded.clone()));
        assert_eq!(UpdateBlock::pending(false, false, unsaved), None);
        assert_eq!(
            UpdateBlock::pending(true, false, unsaved),
            Some(UpdateBlock::Session)
        );
        let mut changed = edit.clone();
        changed.d.v[MEM] += 5;
        assert!(changed.unsaved(&board.initial, std::iter::once(loaded)));
    }
    assert!(edit.unsaved(&board.initial, std::iter::empty()));
}

#[test]
fn update_check_failure_never_offers_install_for_a_cached_version() {
    use crate::updater::{Phase, View};
    let mut view = View {
        version: Some("1.0.0".into()),
        phase: Phase::CheckFailed("Offline".into()),
        ..Default::default()
    };
    assert!(!view.install_offered());
    view.phase = Phase::Checking;
    assert!(view.busy());
    view.phase = Phase::Available;
    assert!(!view.busy() && view.install_offered());
    view.phase = Phase::Restarting;
    assert!(view.busy());
}
