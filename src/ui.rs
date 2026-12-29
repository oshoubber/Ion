use crate::{
    app::*,
    curve_tools::Tool,
    gpu::{self, LABELS},
    model::*,
    paint::*,
};
use std::time::Instant;
const QUIET: u8 = 0;
const PILL: u8 = 1;
const PRIMARY: u8 = 2;
const SELECT: u8 = 3;
const SEGMENT: u8 = 4;
// Only the selection moves. Content, hit targets and text stay at their final positions.
#[derive(Default, Clone, Copy)]
pub struct Selection {
    rail: R,
    from: R,
    to: R,
    current: R,
    started: Option<Instant>,
}
impl Selection {
    fn position(&mut self, rail: R, target: R, now: Instant, motion: bool) -> R {
        const DURATION: f32 = 0.18;
        if self.rail != rail || !motion {
            self.rail = rail;
            self.current = target;
            self.to = target;
            self.started = None;
            return target;
        }
        if self.to != target {
            self.from = self.current;
            self.to = target;
            self.started = Some(now);
        }
        let Some(start) = self.started else {
            return target;
        };
        let elapsed = now.saturating_duration_since(start).as_secs_f32();
        self.current = if elapsed >= DURATION {
            self.started = None;
            target
        } else {
            let t = 1. - (1. - elapsed / DURATION).powi(3);
            r(
                self.from.x + (target.x - self.from.x) * t,
                target.y,
                self.from.w + (target.w - self.from.w) * t,
                target.h,
            )
        };
        self.current
    }
}
fn near(v: &mut f32, on: bool, dt: f32, rise: f32, fall: f32) -> bool {
    let end = if on { 1. } else { 0. };
    if on {
        *v = (*v + dt / rise).min(1.)
    } else {
        *v = (*v - dt / fall).max(0.)
    }
    *v != end
}
fn eased(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}
const HUES: [u32; 6] = [0x54ebbb, 0x49d9fc, 0x8c95ff, 0xcf82ff, 0xff78b5, 0xffab73];
fn spectrum(t: f32) -> u32 {
    let hues = HUES;
    let v = t.clamp(0., 1.) * 4.999;
    mix(hues[v as usize], hues[v as usize + 1], v.fract())
}
impl App {
    pub fn frame(&mut self, p: &Paint) -> windows::core::Result<()> {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().min(0.1);

        self.last = now;
        self.width = p.size.0 as f32 / p.dpi;
        self.height = p.size.1 as f32 / p.dpi;
        let w = self.width;
        let h = self.height;
        let motion = !self.reduced && !self.prefs.0[3];
        let step = if motion { dt } else { 1. };
        let mut moving = false;
        for (id, a) in &mut self.anim {
            moving |= near(&mut a.hot, *id == self.hot, step, 0.105, 0.19);
            moving |= near(&mut a.down, *id == self.down, step, 0.055, 0.145);
            if let Id::Metric(i) = *id {
                moving |= near(&mut a.selected, i == self.metric, step, 0.16, 0.14);
            }
        }
        self.interactive = moving
            || self.down != Id::None
            || self.panel_out
            || (self.modal.is_some() && self.panel_alpha < 1.);
        let animate = motion;
        if animate {
            self.travel = (self.travel + dt * 0.0071) % (4. * std::f32::consts::TAU)
        }
        moving |= animate
            || (matches!(self.page, 1 | 4)
                && self.phase() < 1.
                && self.modal.is_none()
                && crate::charts::changing(
                    &self.history,
                    if self.page == 4 {
                        self.metric..self.metric + 1
                    } else {
                        0..10
                    },
                ));
        let covered = if self.page == 4 {
            self.overview_panel().inset(12.)
        } else {
            R::default()
        };
        p.begin([
            p.size.0 as f32,
            p.size.1 as f32,
            self.travel,
            0.88,
            covered.x * p.dpi,
            covered.y * p.dpi,
            covered.right() * p.dpi,
            covered.bottom() * p.dpi,
        ]);
        self.hits.clear();
        self.header(p);
        if self.page == 4 {
            self.dashboard(p)
        } else if self.page == 0 && self.board.is_some() {
            self.tuning(p)
        } else if self.page == 0 {
            let b = r(32., 110., w - 64., h - 160.);
            p.panel(b);
            p.text(b, &self.problem, 18., true, DIM, 1)
        } else if self.page == 1 {
            self.monitor(p)
        } else if self.page == 2 {
            self.system(p)
        } else {
            self.settings(p)
        }
        if let Some(modal) = self.modal {
            moving |= near(&mut self.panel_alpha, !self.panel_out, step, 0.175, 0.125);
            self.hits.clear();
            self.dialog(p, modal);
            if self.panel_alpha <= 0. && self.panel_out {
                self.modal = None;
                self.panel_out = false;
                self.focus = if matches!(modal, Modal::TrialError | Modal::Review) && self.page == 0
                {
                    Id::Apply
                } else {
                    Id::None
                };
                moving = true
            }
        } else {
            self.panel_out = false;
            if !self.notice.is_empty() {
                let bw = (self.notice.chars().count() as f32 * 7.5 + 46.).min(w - 52.);
                let b = r(
                    (w - bw) / 2.,
                    if self.page == 0 && !self.expanded {
                        75.
                    } else {
                        h - 137.
                    },
                    bw,
                    38.,
                );
                p.fill(b, 19., 0x252833, 1.);
                p.edge(b, 19., ACC, 0.45);
                p.text(b, &self.notice, 13., true, INK, 1);
            } else if self.tool
                && let Some(hit) = self.hits.iter().find(|a| a.id == self.hot)
                && !hit.label.is_empty()
                && !matches!(
                    self.hot,
                    Id::Node(_)
                        | Id::Endpoint(_)
                        | Id::Plot
                        | Id::Slider(_)
                        | Id::Series
                        | Id::Metric(_)
                )
            {
                let bw = hit.label.chars().count() as f32 * 7. + 30.;
                let by = if hit.b.bottom() > h - 64. {
                    hit.b.y - 42.
                } else {
                    hit.b.bottom() + 7.
                };
                let b = r(
                    (hit.b.cx() - bw / 2.).clamp(6., (w - bw - 6.).max(6.)),
                    by,
                    bw,
                    32.,
                );
                p.fill(b, 12., 0x292a37, 1.);
                p.edge(b, 12., 0x494b5d, 1.);
                p.text(b, &hit.label, 12., false, INK, 1);
            }
        }
        if self.down == Id::None && self.hot != self.hit(self.mouse.0, self.mouse.1) {
            self.hot = self.hit(self.mouse.0, self.mouse.1);
            self.tool = false;
            self.hover_time = Instant::now();
            moving = true
        }
        for h in &self.hits {
            if self.focus == h.id {
                let b = h.b.inset(-2.);
                p.edge(b, b.h.min(b.w) * 0.5, ACC, 1.);
            }
        }
        self.rendering = moving || self.interactive;
        p.end()
    }
    fn target(&mut self, id: Id, b: R, label: &str, enabled: bool) -> (f32, f32) {
        self.hits.push(Hit {
            id,
            b,
            label: label.into(),
            enabled,
        });
        let a = self.anim.entry(id).or_insert(Anim {
            hot: 0.,
            down: 0.,
            selected: if id == Id::Metric(self.metric) {
                1.
            } else {
                0.
            },
        });
        if enabled {
            (eased(a.hot), eased(a.down))
        } else {
            (0., 0.)
        }
    }
    fn selection(&mut self, p: &Paint, index: usize, rail: R, target: R) {
        let motion = !self.reduced && !self.prefs.0[3];
        let b = self.selections[index].position(rail, target, self.last, motion);
        self.interactive |= b != target;
        p.fill(b, b.h * 0.5, 0x21313e, 1.);
        p.edge(b, b.h * 0.5, ACC, 0.5);
    }
    fn btn(
        &mut self,
        p: &Paint,
        b: R,
        id: Id,
        label: &str,
        icon: &str,
        style: u8,
        enabled: bool,
        tip: &str,
    ) {
        let (k, d) = self.target(id, b, tip, enabled);
        let mut b = b;
        if style == PRIMARY {
            b.y -= k * (1. - d)
        }
        let rad = b.h / 2.;
        let mut ink = if enabled { mix(DIM, INK, k) } else { 0x5e6071 };
        match style {
            PRIMARY => {
                let fill = if enabled {
                    mix(mix(ACC, 0xffffff, k * 0.24), 0x070911, d * 0.15)
                } else {
                    0x333744
                };
                if enabled {
                    for i in [2., 4., 7., 10.] {
                        p.fill(
                            b.inset(-i),
                            rad + i,
                            ACC,
                            (0.048 + 0.028 * k) * (1. - d * 0.55),
                        )
                    }
                }
                p.fill(b, rad, fill, 1.);
                p.edge(
                    b,
                    rad,
                    0xffffff,
                    if enabled { 0.38 + k * 0.32 } else { 0.05 },
                );
                ink = if enabled { 0x09131a } else { 0xa1a6b5 };
            }
            PILL => {
                p.fill(b, rad, mix(mix(0x20212c, 0x323442, k), 0x111219, d), 1.);
                p.edge(b, rad, mix(0x3b3c4a, ACC, k * 0.46), 1.);
                if enabled {
                    ink = 0xe7e8f4
                }
            }
            SEGMENT => {
                ink = ACC;
                p.fill(b, rad, ACC, k * 0.052 + d * 0.04);
            }
            SELECT => {
                p.fill(b, rad, mix(0x21313e, 0x294355, k), 1.);
                p.edge(b, rad, ACC, 0.36 + 0.34 * k);
                ink = ACC
            }
            _ => {
                let close = id == Id::ToTray;
                p.fill(
                    b,
                    rad,
                    if close { 0xd9435a } else { INK },
                    if close {
                        k * 0.94
                    } else {
                        0.095 * k + 0.075 * d
                    },
                );
                if close && k > 0. {
                    ink = INK
                }
            }
        }
        let fs = if style == PRIMARY {
            15.
        } else if b.h < 34. {
            13.
        } else {
            14.
        };
        let is_nav = matches!(id, Id::Nav(_));
        let sz = match id {
            Id::Cog => 20.,
            Id::Min | Id::Max | Id::ToTray => 16.,
            _ => 18.,
        };
        let gap = if matches!(id, Id::Tab(_)) { 8. } else { 7. };
        let shift = if icon.is_empty() { 0. } else { sz + gap };
        if !icon.is_empty() {
            let xx = if label.is_empty() {
                b.cx()
            } else {
                b.cx() - (p.measure(label, fs) + gap) * 0.5
            };
            p.icon(xx, b.cy(), icon, sz, ink);
        }
        if !label.is_empty() {
            let txt = r(b.x + shift, b.y, b.w - shift, b.h);
            p.text(
                txt,
                label,
                fs,
                true,
                if is_nav && style == SEGMENT { INK } else { ink },
                1,
            );
        }
    }
    fn header(&mut self, p: &Paint) {
        let w = self.width;
        p.logo(r(25., 13., 42., 42.));
        p.text(r(74., 11., 100., 44.), "Ion", 28., true, INK, 0);
        let rail = r((w - 488.) / 2., 11., 488., 46.);
        p.fill(rail, 23., 0x11131c, 1.);
        p.edge(rail, 23., 0x323444, 1.);
        let pages = [
            (4, "Overview", "grid"),
            (0, "Tuning", "sliders"),
            (1, "Monitor", "pulse"),
            (2, "System", "monitor"),
        ];
        let tab = |i: usize| r(rail.x + 4. + i as f32 * 120., 15., 120., 38.);
        if let Some(i) = pages.iter().position(|v| v.0 == self.page) {
            self.selection(p, 0, rail, tab(i));
        } else {
            self.selections[0] = Selection::default();
        }
        for (i, (n, s, g)) in pages.into_iter().enumerate() {
            self.btn(
                p,
                tab(i),
                Id::Nav(n),
                s,
                g,
                if self.page == n { SEGMENT } else { QUIET },
                true,
                s,
            );
        }
        self.btn(
            p,
            r(w - 195., 14., 40., 40.),
            Id::Cog,
            "",
            "gear",
            if self.page == 3 { SELECT } else { QUIET },
            true,
            "Settings",
        );
        if self.updates.view.lock().unwrap().version.is_some() {
            p.dot(w - 161., 20., 4., LIME, 1.);
        }
        p.line(w - 145., 24., w - 145., 44., INK, 0.2, 1.);
        for (i, (id, g, s)) in [
            (Id::Min, "minus", "Minimize"),
            (
                Id::Max,
                if self.maximized { "restore" } else { "max" },
                "Maximize or restore",
            ),
            (Id::ToTray, "close", "Hide in system tray"),
        ]
        .into_iter()
        .enumerate()
        {
            self.btn(
                p,
                r(w - 135. + 42. * i as f32, 15., 38., 38.),
                id,
                "",
                g,
                QUIET,
                true,
                s,
            )
        }
    }
    fn title(&self, p: &Paint, s: &str) {
        p.text(r(33., 72., self.width - 320., 44.), s, 25., true, INK, 0);
        let live = self.ready && self.sample.val[3].is_some();
        let status = if self.dry {
            "Rehearsal"
        } else if live {
            "Live"
        } else {
            "Offline"
        };
        let b = r(
            self.width - if self.dry { 138. } else { 110. },
            79.,
            if self.dry { 108. } else { 80. },
            31.,
        );
        let color = if self.dry {
            SUN
        } else if live {
            LIME
        } else {
            PINK
        };
        p.fill(b, 16., 0x121922, 1.);
        p.edge(b, 16., color, 0.23);
        p.dot(b.x + 17., b.cy(), 6., color, 0.12);
        p.dot(b.x + 17., b.cy(), 3., color, 1.);
        p.text(
            r(b.x + 26., b.y, b.w - 31., 31.),
            status,
            13.,
            true,
            color,
            1,
        );
    }
    fn tuning(&mut self, p: &Paint) {
        let (w, h) = (self.width, self.height);
        let top = if self.expanded { 80. } else { 128. };
        if !self.expanded {
            p.text(
                r(32., 72., w - 475., 44.),
                &self.b().name,
                23.,
                true,
                INK,
                0,
            );
            let ids = if self.tab == 0 {
                [(0, "clock"), (2, "bolt"), (3, "therm")]
            } else {
                [(7, "fan"), (6, "pulse"), (3, "therm")]
            };
            let mut edge = w - 33.;
            for (id, icon) in ids.into_iter().rev() {
                let value =
                    self.sample.val[id].map_or("—".into(), |n| format!("{n} {}", gpu::UNITS[id]));
                let width = p.text_width(&value, 15., false) + 4.;
                p.text(r(edge - width, 78., width, 32.), &value, 15., false, INK, 2);
                p.icon(edge - width - 13., 94., icon, 18., COLORS[id]);
                edge -= if id == 3 { 106. } else { 133. };
            }
        }
        let side = if self.expanded {
            0.
        } else {
            (w * 0.276).clamp(296., 350.)
        };
        let gap = if self.expanded { 0. } else { 16. };
        let b = r(24., top, w - 48. - side - gap, h - top - 105.);
        p.panel(b);
        self.chart(p, b);
        if !self.expanded {
            self.controls(p, r(w - 24. - side, top, side, b.h))
        }
        self.footer(p, r(24., h - 89., w - 48., 69.));
        if let Some(tool) = self.curve_tool {
            self.hits.retain(|hit| match tool {
                Tool::Menu => matches!(
                    hit.id,
                    Id::CurveMenu | Id::Shape | Id::MovePlateau | Id::Flat
                ),
                Tool::Pick => matches!(hit.id, Id::Endpoint(_) | Id::CancelCurve),
                _ => matches!(hit.id, Id::ToolStep(_) | Id::UseCurve | Id::CancelCurve),
            });
        }
    }
    fn controls(&mut self, p: &Paint, b: R) {
        p.panel(b);
        let x = b.x + 22.;
        let right = b.right() - 22.;
        let width = right - x;
        let active = self.session.is_none();
        let core = self.tab == 0;
        let mode = self.e().d.mode;
        let rail = r(x - 3., b.y + 13., width + 6., 40.);
        p.fill(rail, 20., 0x0c0d14, 1.);
        p.edge(rail, 20., 0x313242, 1.);
        if core {
            self.selection(
                p,
                2,
                rail,
                r(
                    x + if self.limits { width * 0.5 } else { 0. },
                    rail.y + 3.,
                    width * 0.5,
                    34.,
                ),
            );
            for (i, label) in ["Clocks", "Limits"].into_iter().enumerate() {
                let selected = self.limits == (i == 1);
                self.btn(
                    p,
                    r(x + i as f32 * width * 0.5, rail.y + 3., width * 0.5, 34.),
                    Id::Limits(i == 1),
                    label,
                    "",
                    if selected { SEGMENT } else { QUIET },
                    true,
                    if i == 0 {
                        "Core and memory offsets"
                    } else {
                        "Power, thermal cutoff and voltage boost"
                    },
                );
            }
        } else if self.b().caps.fan {
            self.selection(
                p,
                3,
                rail,
                r(x + mode as f32 * width / 3., rail.y + 3., width / 3., 34.),
            );
            for (i, (name, desc)) in [
                ("Auto", "GPU firmware manages fan speed"),
                ("Fixed", "Set a speed with a thermal safety floor"),
                ("Curve", "Follow your temperature curve"),
            ]
            .into_iter()
            .enumerate()
            {
                self.btn(
                    p,
                    r(x + i as f32 * width / 3., rail.y + 3., width / 3., 34.),
                    Id::Mode(i),
                    name,
                    "",
                    if mode == i { SEGMENT } else { QUIET },
                    active,
                    desc,
                );
            }
        } else {
            p.icon(rail.x + 24., rail.cy(), "lock", 16., DIM);
            p.text(rail.inset(4.), "Fan monitoring", 14., true, DIM, 1);
        }
        let fields: &[usize] = if !core {
            if mode == 1 { &[FAN] } else { &[] }
        } else if self.limits {
            &[POWER, TEMP, VOLT]
        } else {
            &[CORE, MEM]
        };
        let dy = if core && self.limits {
            ((b.h - 213.) / 3.).clamp(73., 105.)
        } else {
            105.
        };
        for (k, &i) in fields.iter().enumerate() {
            let cy = b.y + 84. + k as f32 * dy;
            p.text(
                r(x, cy, width - 102., 28.),
                NAMES[i],
                14.,
                true,
                0xe6e6f0,
                0,
            );
            let supported = self.b().caps.control(i);
            if !supported || self.b().bounds[i].0 == self.b().bounds[i].1 {
                p.text(
                    r(right - 103., cy, 103., 28.),
                    "Unavailable",
                    13.,
                    false,
                    DIM,
                    2,
                );
                p.line(x, cy + 46., right, cy + 46., INK, 0.09, 1.);
                continue;
            }
            self.field(p, r(right - 103., cy, 103., 28.), i, active);
            self.slider(p, r(x + 11., cy + 46., width - 22., 4.), i, active);
        }
        let split = b.y + 77. + fields.len() as f32 * dy;
        if !fields.is_empty() {
            p.line(x, split, right, split, INK, 0.09, 1.);
        }
        if core && self.limits {
            p.text(
                r(x, split + 16., width, 26.),
                "Temperature cutoff",
                14.,
                true,
                INK,
                0,
            );
            for (i, t) in [
                "Ion tries to revert your changes",
                "when the GPU reaches this limit.",
            ]
            .iter()
            .enumerate()
            {
                p.text(
                    r(x, split + 46. + i as f32 * 21., width, 22.),
                    t,
                    13.,
                    false,
                    DIM,
                    0,
                );
            }
        } else if (core && !self.b().caps.curve) || (!core && !self.b().caps.fan) {
            p.text(
                r(x, split + 20., width, 26.),
                "Live readings",
                15.,
                true,
                INK,
                0,
            );
            let channels = if core { [0, 1, 2] } else { [3, 6, 7] };
            for (i, channel) in channels.into_iter().enumerate() {
                let row = r(x, split + 57. + i as f32 * 32., width, 27.);
                let value = self.sample.val[channel]
                    .filter(|_| self.ready)
                    .map_or_else(|| "—".into(), |v| format!("{v} {}", gpu::UNITS[channel]));
                p.text(row, LABELS[channel], 14., false, DIM, 0);
                p.text(row, &value, 14., true, INK, 2);
            }
        } else {
            let vx = self
                .curve_preview
                .as_ref()
                .map_or_else(|| self.val(X), |p| p.comparison.0);
            let (name, rows) = if let Some(preview) = &self.curve_preview {
                let (mv, old, new) = preview.comparison;
                (
                    if old == new {
                        format!("At {mv} mV")
                    } else {
                        format!("Largest change · {mv} mV")
                    },
                    [
                        ("Before", format!("{old} MHz")),
                        ("Preview", format!("{new} MHz")),
                        ("Change", format!("{:+} MHz", new - old)),
                    ],
                )
            } else if core {
                let current = self
                    .current
                    .as_ref()
                    .and_then(|c| c.iter().find(|p| p.0 == vx))
                    .map(|p| p.1);
                let draft = self.val(Y);
                (
                    format!("At {vx} mV"),
                    [
                        (
                            "Current",
                            current.map_or("—".into(), |v| format!("{v} MHz")),
                        ),
                        ("Draft", format!("{draft} MHz")),
                        (
                            "Change",
                            current.map_or("—".into(), |v| format!("{:+} MHz", draft - v)),
                        ),
                    ],
                )
            } else {
                let live = |i: usize| {
                    self.sample.val[i].map_or("—".into(), |v| format!("{v} {}", gpu::UNITS[i]))
                };
                (
                    ["Automatic control", "Fixed speed", "Custom curve"][mode].to_owned(),
                    [
                        ("Temperature", live(3)),
                        ("Current speed", live(6)),
                        (
                            if mode == 0 {
                                "Control"
                            } else if self
                                .session
                                .as_ref()
                                .is_some_and(|s| s.until.is_some() || s.kept)
                            {
                                if self.dry {
                                    "Simulated target"
                                } else {
                                    "Applied target"
                                }
                            } else {
                                "Draft target"
                            },
                            if mode == 0 {
                                "Firmware".into()
                            } else {
                                self.sample.val[3].map_or("—".into(), |t| {
                                    format!("{} %", self.e().d.fan_value(t))
                                })
                            },
                        ),
                    ],
                )
            };
            p.text(r(x, split + 20., width, 26.), &name, 15., true, INK, 0);
            for (i, (label, value)) in rows.iter().enumerate() {
                let row = r(x, split + 57. + i as f32 * 32., width, 27.);
                p.text(row, label, 14., false, DIM, 0);
                p.text(row, value, 14., true, if i == 1 { ACC } else { INK }, 2)
            }
            if core
                && self.show_stock
                && let Some(stock) = &self.b().stock
                && let Some((_, mhz)) = stock.raw.iter().find(|(mv, _)| *mv == vx)
            {
                let row = r(x, split + 153., width, 27.);
                p.text(row, "Stock", 14., false, DIM, 0);
                p.text(row, &format!("{mhz} MHz"), 14., true, 0x53edc6, 2);
            }
            if !core {
                let help = if mode == 0 {
                    [
                        "Firmware manages the fans.",
                        "Choose Fixed or Curve to adjust.",
                    ]
                } else if self.session.is_some() {
                    if self.dry {
                        ["Rehearsal only.", "Fan speed stays unchanged."]
                    } else {
                        [
                            "Fans ramp up or down gradually.",
                            "Heat protection can raise the target.",
                        ]
                    }
                } else if self.dry {
                    [
                        "Rehearse to preview the trial.",
                        "Fan speed stays unchanged.",
                    ]
                } else if self.blocked {
                    [
                        "Close other tuners before Apply.",
                        "Your fan target is still a draft.",
                    ]
                } else {
                    [
                        "Select Apply to test for 15 seconds.",
                        "Choose Keep to stay in this mode.",
                    ]
                };
                for (i, t) in help.iter().enumerate() {
                    let highlight = mode != 0 && i == 0 && self.session.is_none();
                    p.text(
                        r(x, split + 172. + i as f32 * 22., width, 24.),
                        t,
                        13.,
                        highlight,
                        if highlight { ACC } else { DIM },
                        0,
                    );
                }
            }
        }
    }
    fn field(&mut self, p: &Paint, b: R, i: usize, enabled: bool) {
        let label = if self.tab == 1 && i == X {
            "GPU temperature"
        } else if self.tab == 1 && i == Y {
            "Fan duty"
        } else {
            NAMES[i]
        };
        let (k, _) = self.target(Id::Field(i), b, label, enabled);
        let edit = self.input.as_ref().filter(|a| a.0 == i);
        let unit = if self.tab == 1 && i == X {
            "°C"
        } else if self.tab == 1 && i == Y {
            "%"
        } else {
            UNITS[i]
        };
        let v = self.val(i);
        let mut s = if (i == CORE || i == MEM) && v > 0 {
            format!("+{v}")
        } else {
            v.to_string()
        };
        if let Some((_, typed, sel)) = edit {
            s = typed.clone();
            if !sel {
                s.push('|')
            }
        }
        p.fill(
            b,
            b.h / 2.,
            if edit.is_some_and(|a| a.2) {
                0x27415a
            } else {
                0x0c0d14
            },
            1.,
        );
        p.edge(
            b,
            b.h / 2.,
            if edit.is_some() {
                ACC
            } else {
                mix(0x383948, ACC, k * 0.65)
            },
            1.,
        );
        p.text(
            b,
            &format!("{s} {unit}"),
            if i >= 6 { 14. } else { 13. },
            true,
            if enabled { INK } else { FAINT },
            1,
        )
    }
    fn slider(&mut self, p: &Paint, b: R, i: usize, enabled: bool) {
        let scale = self.scale(i);
        let x = scale.x(b, self.val(i));
        let y = b.y;
        self.tracks[i] = b;
        let (k, d) = self.target(
            Id::Slider(i),
            r(b.x - 13., y - 13., b.w + 26., 26.),
            NAMES[i],
            enabled,
        );
        let color = if enabled { ACC } else { 0x676979 };
        p.fill(r(b.x, y - 2., b.w, 4.), 2., 0x353746, 1.);
        if x > b.x {
            p.fill(r(b.x, y - 2., x - b.x, 4.), 2., color, 0.84)
        }
        if scale.step == 5 {
            let z = scale.x(b, scale.default);
            let at_default = self.val(i) == scale.default;
            let label = if i == FAN {
                format!("Default {}%", scale.default)
            } else {
                format!("Default {} MHz", scale.default)
            };
            let width = p.text_width(&label, 11.5, true) + 18.;
            let tag = r(
                (z - width / 2.).clamp(b.x - 10., b.right() + 10. - width),
                y + 13.,
                width,
                20.,
            );
            let (hot, _) = self.target(
                Id::SliderDefault(i),
                tag,
                "Reset this slider to its default",
                enabled,
            );
            let tint = if !enabled {
                FAINT
            } else if at_default {
                ACC
            } else {
                mix(DIM, INK, hot)
            };
            // Keep the tick visible above and below the handle, even at zero.
            p.fill(r(z - 1., y - 10., 2., 20.), 1., tint, 1.);
            p.fill(tag, 10., tint, 0.07 + hot * 0.09);
            p.text(tag, &label, 11.5, true, tint, 1);
        }
        let w = 26. + 2. * k - 1.5 * d;
        let thumb = r(x - w / 2., y - 6., w, 12.);
        for a in [2., 4., 6.] {
            p.fill(thumb.inset(-a), 6. + a, color, 0.045 + 0.034 * k)
        }
        p.fill(thumb, 6., mix(color, INK, 0.15), 1.);
        p.fill(
            r(x - w / 2. + 1., y - 5., w - 2., 8.),
            4.,
            mix(color, 0xffffff, 0.66),
            1.,
        );
        p.edge(thumb, 6., 0xffffff, 0.64);
    }
    fn footer(&mut self, p: &Paint, b: R) {
        p.panel(b);
        let y = b.cy();
        let x = b.x + 21.;
        let right = b.right() - 19.;
        let live = self.session.is_some();
        p.text(r(x, y - 18., 78., 36.), "Profiles", 15., true, INK, 0);
        for i in 0..5 {
            let u = x + 75. + i as f32 * 43.;
            self.btn(
                p,
                r(u, y - 18., 36., 36.),
                Id::Slot(i),
                &(i + 1).to_string(),
                "",
                if self.slot == i { SELECT } else { PILL },
                !live,
                if self.slots[i] {
                    "Load saved draft"
                } else {
                    "Select empty slot"
                },
            );
            if self.slots[i] {
                p.dot(u + 18., y + 12., 1.8, ACC, 1.)
            }
        }
        self.btn(
            p,
            r(x + 297., y - 19., 93., 38.),
            Id::Save,
            if !self.dirty() && !live {
                "Capture"
            } else {
                "Save"
            },
            if !self.dirty() && !live { "" } else { "save" },
            PILL,
            !self.locked,
            if self.locked {
                "Unlock profiles before saving"
            } else {
                "Save this GPU profile  ·  Ctrl+S"
            },
        );
        self.btn(
            p,
            r(x + 397., y - 19., 38., 38.),
            Id::Lock,
            "",
            if self.locked { "lock" } else { "unlock" },
            if self.locked { SELECT } else { QUIET },
            true,
            if self.locked {
                "Unlock all profiles"
            } else {
                "Lock all profiles"
            },
        );
        let status = if self.restore_uncertain() {
            "Check GPU"
        } else if live {
            "Applied"
        } else if self.dirty() {
            "Draft changes"
        } else if self.blocked && !self.dry {
            "Tuner conflict"
        } else {
            "In sync"
        };
        let color = if live {
            LIME
        } else if self.dirty() {
            SUN
        } else {
            DIM
        };
        let text_w = right - 282. - x - 444.;
        if text_w > 105. {
            p.text(
                r(x + 444., y - 16., text_w, 32.),
                status,
                13.,
                true,
                color,
                2,
            )
        }
        self.btn(
            p,
            r(right - 254., y - 21., 99., 42.),
            Id::ResetMenu,
            "Reset  ▾",
            "",
            if self.reset_open { SELECT } else { PILL },
            !live || self.session.as_ref().is_some_and(|s| s.kept),
            if live {
                "Revert to previous settings"
            } else {
                "Reset draft…"
            },
        );
        self.btn(
            p,
            r(right - 143., y - 21., 143., 42.),
            Id::Apply,
            if self.restore_uncertain() {
                "Details"
            } else if self.dry && !live {
                "Rehearse"
            } else {
                "Apply"
            },
            if self.restore_uncertain() {
                ""
            } else {
                "check"
            },
            if self.restore_uncertain() {
                PILL
            } else {
                PRIMARY
            },
            !live && (self.dirty() || self.restore_uncertain()),
            if live {
                "Applied. Use Reset to revert to previous settings."
            } else if self.restore_uncertain() {
                "Check the last recovery result before tuning again"
            } else {
                "Apply changes and choose Keep within 15 seconds"
            },
        );
        if self.reset_open && live {
            self.hits.retain(|h| h.id == Id::ResetMenu);
            let menu = r(right - 323., y - 85., 238., 54.);
            p.fill(menu.inset(-4.), 22., 0x060711, 0.46);
            p.fill(menu, 18., 0x1b1d29, 1.);
            p.edge(menu, 18., 0x424654, 1.);
            self.btn(
                p,
                menu.inset(8.),
                Id::End,
                "Revert to previous settings",
                "",
                QUIET,
                self.session.as_ref().is_some_and(|s| s.kept),
                "Restore the settings from before Apply and keep your draft",
            );
        } else if self.reset_open {
            self.hits.retain(|h| h.id == Id::ResetMenu);
            let menu = r(right - 305., y - 167., 202., 136.);
            p.fill(menu.inset(-4.), 22., 0x060711, 0.46);
            p.fill(menu, 18., 0x1b1d29, 1.);
            p.edge(menu, 18., 0x424654, 1.);
            let saved = self.slots[self.slot];
            let core = self.tab == 0;
            let stock = if core {
                self.b().stock.is_some()
            } else {
                self.b().caps.fan
            };
            let profile = format!(
                "{} {}",
                if saved {
                    "Saved profile"
                } else {
                    "Empty profile"
                },
                self.slot + 1
            );
            for (i, (id, label, enabled, tip)) in [
                (
                    Id::ResetProfile,
                    profile.as_str(),
                    saved,
                    "Reload the selected profile",
                ),
                (
                    Id::Reset,
                    "Opening settings",
                    true,
                    "Restore all settings read at launch",
                ),
                (
                    Id::ResetStock,
                    if core {
                        "Stock V/F curve"
                    } else {
                        "Automatic fan"
                    },
                    stock,
                    if !stock && !core {
                        self.b().caps.fan_reason
                    } else if !stock {
                        "No verified driver stock curve"
                    } else if core {
                        "Reset only the voltage curve and core offset"
                    } else {
                        "Return fan control to firmware"
                    },
                ),
            ]
            .into_iter()
            .enumerate()
            {
                self.btn(
                    p,
                    r(menu.x + 8., menu.y + 8. + 41. * i as f32, menu.w - 16., 38.),
                    id,
                    label,
                    "",
                    QUIET,
                    enabled,
                    tip,
                );
            }
        }
    }
}
impl App {
    fn curve_bar(&mut self, p: &Paint, x: f32, right: f32, y: f32, tool: Tool) {
        let cy = y + 34.;
        let cancel = r(right - 180., cy - 17., 76., 34.);
        if tool == Tool::Pick {
            p.text(
                r(x, cy - 17., right - x - 100., 34.),
                &format!(
                    "From {} mV   ·   Click another node to smooth between",
                    self.val(X)
                ),
                14.,
                true,
                ACC,
                0,
            );
            self.btn(
                p,
                r(right - 80., cy - 17., 80., 34.),
                Id::CancelCurve,
                "Cancel",
                "",
                PILL,
                true,
                "Close without changes  ·  Esc",
            );
            return;
        }
        let end = cancel.x - 16.;
        let preview = self.curve_preview.as_ref().unwrap();
        let can_use = preview.blocked.is_none() && preview.edit.d != self.e().d;
        let msg = preview.blocked.clone();
        if tool == Tool::Readback {
            let (mv, before, after) = preview.comparison;
            p.text(
                r(x, cy - 23., end - x, 23.),
                "Lower driver readings  ·  Preview only",
                14.,
                true,
                INK,
                0,
            );
            p.text(
                r(x, cy, end - x, 23.),
                &format!("Largest change   {mv} mV   ·   {before} → {after} MHz"),
                13.,
                false,
                ACC,
                0,
            );
        }
        if let Tool::Plateau { mv } = tool {
            let index = self.b().plateau(&self.e().d).unwrap();
            let (old, f) = self.line().points[index];
            p.text(r(x, y + 4., 148., 26.), "Move plateau", 14., true, INK, 0);
            p.text(
                r(x, y + 27., 145., 24.),
                &format!("Keep {} MHz", f + self.val(CORE)),
                13.,
                true,
                ACC,
                0,
            );
            let l = x + 138.;
            for (dir, pos, icon, tip) in [
                (-1, l, "minus", "Previous voltage step"),
                (1, end - 32., "plus", "Next voltage step"),
            ] {
                let enabled = self.b().plateau_step(&self.e().d, mv, dir).is_some();
                self.btn(
                    p,
                    r(pos, cy - 22., 32., 32.),
                    Id::ToolStep(dir),
                    "",
                    icon,
                    PILL,
                    enabled,
                    tip,
                );
            }
            p.text(
                r(l + 33., cy - 23., end - l - 66., 33.),
                &format!("{old} → {mv} mV"),
                14.,
                true,
                INK,
                1,
            );
        }
        if let Some(info) = msg {
            p.text(
                r(x, y + 45., right - x, 21.),
                &info,
                12.,
                false,
                0xffb787,
                0,
            );
        }
        self.btn(
            p,
            cancel,
            Id::CancelCurve,
            "Cancel",
            "",
            QUIET,
            true,
            "Close without changes  ·  Esc",
        );
        self.btn(
            p,
            r(right - 101., cy - 17., 101., 34.),
            Id::UseCurve,
            "Use draft",
            "",
            if can_use { SELECT } else { PILL },
            can_use,
            "Accept this edit only  ·  Apply remains separate",
        );
    }

    fn curve_dropdown(&mut self, p: &Paint, right: f32, y: f32) {
        let menu = r(right - 211., y - 130., 211., 136.);
        p.fill(menu.inset(-4.), 22., 0x060711, 0.46);
        p.fill(menu, 18., 0x1b1d29, 1.);
        p.edge(menu, 18., 0x424654, 1.);
        let plateau = self.b().plateau(&self.e().d).is_some();
        for (i, (id, label, icon, enabled, tip)) in [
            (
                Id::Shape,
                "Smooth between",
                "curve",
                true,
                "Pick a second node  ·  Shortcut: Shift-click",
            ),
            (
                Id::MovePlateau,
                "Move plateau",
                "sliders",
                plateau,
                if plateau {
                    "Shift the start of the flat section at the same MHz"
                } else {
                    "Use Flatten right to create a plateau first"
                },
            ),
            (
                Id::Flat,
                "Flatten right",
                "flat",
                self.sel() + 1 < self.line().points.len(),
                "Hold this frequency at higher voltages",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let row = r(menu.x + 8., menu.y + 8. + 41. * i as f32, menu.w - 16., 38.);
            self.btn(p, row, id, "", "", QUIET, enabled, tip);
            let c = if !enabled {
                0x7d8090
            } else if self.hot == id || self.focus == id {
                ACC
            } else {
                INK
            };
            p.icon(row.x + 21., row.cy(), icon, 17., c);
            p.text(
                r(row.x + 41., row.y, row.w - 46., row.h),
                label,
                14.,
                true,
                c,
                0,
            );
        }
    }

    fn curve_unavailable(&self, p: &Paint, b: R) {
        let caps = &self.b().caps;
        let (title, icon, reason) = if self.tab == 0 {
            ("Voltage curve unavailable", "curve", caps.curve_reason)
        } else {
            ("Fan control unavailable", "fan", caps.fan_reason)
        };
        let mid = b.cy() + 23.;
        p.dot(b.cx(), mid - 72., 26., ACC, 0.08);
        p.icon(b.cx(), mid - 72., icon, 24., ACC);
        let row = |y| r(b.x + 16., mid + y, b.w - 32., 28.);
        p.text(row(-34.), title, 19., true, INK, 1);
        p.text(row(0.), reason, 14., false, DIM, 1);
        let available = [
            ("V/F curve", caps.curve),
            ("Clocks", caps.core || caps.memory),
            ("Limits", caps.power || caps.boost),
            ("Fan curve", caps.fan),
        ]
        .into_iter()
        .filter_map(|(label, supported)| supported.then_some(label))
        .collect::<Vec<_>>();
        if !available.is_empty() {
            p.text(row(53.), "Available on this GPU", 13., false, DIM, 1);
            p.text(row(78.), &available.join("    ·    "), 14., true, ACC, 1);
        }
    }
    fn chart(&mut self, p: &Paint, b: R) {
        let core = self.tab == 0;
        let available = self.b().caps.graph(self.tab);
        let wide = b.w > 695.;
        let x = b.x + 20.;
        let right = b.right() - 18.;
        let y = b.y + 31.;
        let active = self.session.is_none();
        let first = if wide { 186. } else { 120. };
        let rail = r(x - 3., y - 21., first + 122., 42.);
        p.fill(rail, 21., 0x0c0d14, 1.);
        p.edge(rail, 21., 0x303240, 1.);
        let tab = |i: usize| {
            r(
                if i == 0 { x } else { x + first },
                y - 18.,
                if i == 0 { first } else { 116. },
                36.,
            )
        };
        self.selection(p, 1, rail, tab(self.tab));
        for (i, (s, icon)) in [
            (
                if wide {
                    "Voltage / frequency"
                } else {
                    "V/F curve"
                },
                "curve",
            ),
            ("Fan curve", "fan"),
        ]
        .into_iter()
        .enumerate()
        {
            self.btn(
                p,
                tab(i),
                Id::Tab(i),
                s,
                icon,
                if i == self.tab { SEGMENT } else { QUIET },
                true,
                s,
            )
        }
        if core && available {
            let x = right - 257.;
            if x > rail.right() + 48. {
                p.text(r(x - 46., y - 14., 37., 28.), "Step", 12.5, true, DIM, 2);
            }
            let step_rail = r(x - 3., y - 18., 134., 36.);
            p.fill(step_rail, 18., 0x0c0d14, 1.);
            p.edge(step_rail, 18., 0x303240, 1.);
            self.selection(
                p,
                4,
                step_rail,
                r(if self.step == 1 { x } else { x + 64. }, y - 15., 64., 30.),
            );
            for (i, value) in [1, 15].into_iter().enumerate() {
                self.btn(
                    p,
                    r(x + i as f32 * 64., y - 15., 64., 30.),
                    Id::Step(value),
                    &format!("{value} MHz"),
                    "",
                    if self.step == value { SEGMENT } else { QUIET },
                    true,
                    &format!("Drag or nudge by {value} MHz. Type any exact value."),
                )
            }
        }
        for (i, (id, icon, tip, ena)) in [
            (
                Id::Undo,
                "undo",
                "Undo  ·  Ctrl+Z",
                !self.undo.is_empty() && active,
            ),
            (
                Id::Redo,
                "redo",
                "Redo  ·  Ctrl+Shift+Z",
                !self.redo.is_empty() && active,
            ),
            (
                Id::Expand,
                if self.expanded { "shrink" } else { "expand" },
                "Toggle full editor",
                available || self.expanded,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            self.btn(
                p,
                r(right - 114. + i as f32 * 39., y - 18., 36., 36.),
                id,
                "",
                icon,
                QUIET,
                ena,
                tip,
            )
        }
        if !available {
            self.curve_unavailable(p, b);
            return;
        }
        let plot = r(b.x + 66., b.y + 94., b.w - 103., b.h - 202.);
        let (x0, x1) = if core {
            let lo = self.b().base[0].0.min(450) as f32;
            let hi = self.b().base.last().unwrap().0.max(1250) as f32;
            let span = (hi - lo) / self.zoom;
            let a = (self.center - span / 2.).clamp(lo, hi - span);
            (a, a + span)
        } else {
            (30., 90.)
        };
        self.graph = Graph {
            b: plot,
            x0,
            x1,
            y0: 0.,
            y1: if !core {
                100.
            } else if self.b().base.last().is_some_and(|p| p.1 > 3600) {
                4200.
            } else {
                3600.
            },
        };
        let g = self.graph;
        let unit = if core { "MHz" } else { "Fan %" };
        p.text(
            r(b.x + 12., plot.y - 32., 44., 24.),
            unit,
            12.,
            true,
            DIM,
            2,
        );
        let ticks = if core { g.y1 as i32 / 600 } else { 5 };
        for i in 0..=ticks {
            let v = (g.y1 * i as f32 / ticks as f32) as i32;
            let yy = g.py(v);
            p.text(
                r(b.x + 9., yy - 12., 44., 24.),
                &v.to_string(),
                12.5,
                false,
                DIM,
                2,
            );
            p.line(
                plot.x,
                yy,
                plot.right(),
                yy,
                0xd0d8ff,
                if i == 0 { 0.19 } else { 0.085 },
                1.,
            );
        }
        let step = if !core {
            10
        } else if x1 - x0 > 525. {
            100
        } else if x1 - x0 > 260. {
            50
        } else if x1 - x0 < 110. {
            10
        } else {
            25
        };
        for v in (0..=1300).step_by(step) {
            if (v as f32) < x0 || (v as f32) > x1 {
                continue;
            }
            let xx = g.px(v);
            p.line(xx, plot.y, xx, plot.bottom(), 0xc5cbff, 0.08, 1.);
            p.text(
                r(xx - 22., plot.bottom() + 5., 44., 25.),
                &v.to_string(),
                12.5,
                false,
                DIM,
                1,
            );
        }
        p.text(
            r(right - 148., plot.y - 32., 140., 24.),
            if core {
                "Voltage (mV)"
            } else {
                "Temperature (°C)"
            },
            12.,
            true,
            DIM,
            2,
        );
        self.target(
            Id::Plot,
            plot.inset(-8.),
            "Double-click to add a point",
            active,
        );
        let mut line = Vec::new();
        let mut base = Vec::new();
        let reference;
        if core {
            let source = self
                .current
                .as_deref()
                .filter(|_| self.ready)
                .unwrap_or(&self.b().base);
            let preview = self.curve_preview.as_ref();
            reference = if preview.is_some() {
                "Before edit"
            } else if self.ready && self.current.is_some() {
                "Current curve"
            } else {
                "Opening curve"
            };
            for &(x, y) in source {
                let xx = g.px(x);
                if xx >= plot.x && xx <= plot.right() {
                    let now = self.b().freq(&self.e().d, x);
                    let draft = preview.map_or(now, |pr| self.b().freq(&pr.edit.d, x));
                    line.push((xx, g.py(draft)));
                    base.push((xx, g.py(if preview.is_some() { now } else { y })));
                }
            }
        } else {
            for &(x, y) in &self.line().points {
                line.push((g.px(x), g.py(y)))
            }
            // Auto exposes actual duty, not the firmware's private fan map.
            if self.session.as_ref().is_some_and(|s| s.kept) && self.e().d.mode != 0 {
                reference = "Active fan target";
                for t in 30..=85 {
                    base.push((g.px(t), g.py(self.e().d.fan_value(t))))
                }
            } else {
                reference = "Current fan speed";
                if let Some(speed) = self.sample.val[6] {
                    base.extend([(plot.x, g.py(speed)), (plot.right(), g.py(speed))]);
                }
            }
        }
        let legend_y = plot.y - 20.;
        if base.len() > 1 {
            p.reference(&[(plot.x, legend_y), (plot.x + 22., legend_y)]);
            p.text(
                r(plot.x + 29., legend_y - 12., 130., 24.),
                reference,
                12.,
                false,
                DIM,
                0,
            );
        }
        p.area(
            &line,
            plot.bottom(),
            plot.y,
            if core { 0x9976ff } else { LIME },
        );
        p.reference(&base);
        if core {
            let available = self.b().stock.is_some();
            let enabled = self.show_stock && available;
            let pill = r(plot.x + 130., legend_y - 12., 88., 24.);
            let (k, _) = self.target(
                Id::StockOverlay,
                pill,
                if available {
                    "Compare with the driver stock curve"
                } else {
                    "Stock curve unavailable on this driver"
                },
                available,
            );
            let tint = if enabled {
                0x53edc6
            } else if available {
                DIM
            } else {
                FAINT
            };
            p.fill(
                pill,
                12.,
                tint,
                if enabled { 0.13 } else { 0.04 } + k * 0.06,
            );
            p.edge(pill, 12., tint, if enabled { 0.55 } else { 0.2 });
            p.text(
                r(pill.x + 34., pill.y, 50., 24.),
                "Stock",
                12.,
                true,
                tint,
                0,
            );
            for i in 0..3 {
                p.dot(pill.x + 12. + i as f32 * 6., legend_y, 1.6, tint, 1.);
            }
            if enabled {
                let path = self
                    .b()
                    .stock
                    .as_ref()
                    .unwrap()
                    .raw
                    .iter()
                    .filter_map(|&(x, y)| {
                        let xx = g.px(x);
                        (xx >= plot.x && xx <= plot.right()).then_some((xx, g.py(y)))
                    })
                    .collect::<Vec<_>>();
                p.stock(&path);
            }
        }

        let hue = |x: f32| {
            if core {
                spectrum((x - plot.x) / plot.w)
            } else {
                LIME
            }
        };
        if core {
            let _ = p.curve(&line, plot, &HUES);
        } else {
            p.trace(&line, LIME, 2.5);
        }
        let displayed = self.curve_preview.as_ref().map_or(self.e(), |v| &v.edit);
        let selected = displayed.selected[self.tab];
        let mut sel = selected;
        if let Id::Node(i) | Id::Endpoint(i) = self.hot
            && i < self.line().points.len()
            && self.down == Id::None
        {
            sel = i
        }
        let mut nodes = vec![];
        for (i, &(x, y)) in displayed.d.lines[self.tab].points.iter().enumerate() {
            let y = y + if core { self.e().d.v[CORE] } else { 0 };
            let xx = g.px(x);
            let yy = g.py(y);
            if xx < plot.x - 0.5 || xx > plot.right() + 0.5 {
                continue;
            }
            let sample = core && displayed.samples.contains(&x);
            nodes.push((i, x, y, xx, yy, sample))
        }
        let hover = matches!(self.hot, Id::Plot) && self.down == Id::None;
        let label = if hover {
            let (x, y) = g.values(self.mouse.0, self.mouse.1);
            let x = if core {
                self.b()
                    .base
                    .iter()
                    .min_by_key(|v| (v.0 - x).abs())
                    .unwrap()
                    .0
            } else {
                x.clamp(30, 85)
            };
            let y = y.clamp(if core { 100 } else { self.b().bounds[FAN].0 }, g.y1 as i32);
            Some((0, x, y, g.px(x), g.py(y), false))
        } else {
            nodes.iter().find(|a| a.0 == sel).copied()
        };
        if let Some((_, vx, vy, sx, sy, _)) = label {
            let c = if hover { DIM } else { hue(sx) };
            let mut a = sy;
            while a < plot.bottom() {
                p.line(sx, a, sx, (a + 4.).min(plot.bottom()), c, 0.51, 1.);
                a += 8.
            }
            let mut a = plot.x;
            while a < sx {
                p.line(a, sy, (a + 4.).min(sx), sy, c, 0.42, 1.);
                a += 8.
            }
            if hover {
                p.ring(sx, sy, 5., INK, 0.8, 1.3)
            }
            let bw = if core { 154. } else { 119. };
            let bb = [
                (14., -43.),
                (-bw - 14., -43.),
                (14., 14.),
                (-bw - 14., 14.),
                (14., -78.),
                (-bw - 14., -78.),
            ]
            .into_iter()
            .map(|(dx, dy)| r(sx + dx, sy + dy, bw, 30.))
            .find(|b| {
                b.x >= plot.x
                    && b.right() <= plot.right()
                    && b.y >= plot.y
                    && b.bottom() <= plot.bottom()
                    && !nodes.iter().any(|v| b.inset(-8.).has(v.3, v.4))
            })
            .unwrap_or_else(|| {
                r(
                    if sx + bw + 17. < plot.right() {
                        sx + 14.
                    } else {
                        sx - bw - 14.
                    },
                    if sy < plot.y + 47. {
                        sy + 14.
                    } else {
                        sy - 43.
                    },
                    bw,
                    30.,
                )
            });
            p.fill(bb, 15., 0x232332, 1.);
            p.edge(bb, 15., c, 0.6);
            p.text(
                bb,
                &if core {
                    format!("{vx} mV  ·  {vy} MHz")
                } else {
                    format!("{vx} °C  ·  {vy}%")
                },
                13.,
                true,
                INK,
                1,
            )
        }
        for (i, x, y, xx, yy, sample) in nodes {
            let label = if core {
                format!("{x} mV, {y} MHz")
            } else {
                format!("{x} degrees, {y}%")
            };
            let id = if self.curve_tool == Some(Tool::Pick) {
                Id::Endpoint(i)
            } else {
                Id::Node(i)
            };
            let (k, _) = self.target(id, r(xx - 11., yy - 11., 22., 22.), &label, active);
            let c = hue(xx);
            let pinned = i == selected;
            if sample && !pinned && self.hot != id && self.zoom < 2. {
                continue;
            }
            if pinned {
                p.ring(xx, yy, 10., c, 0.85, 1.4);
                p.dot(xx, yy, 9., 0x171622, 1.)
            }
            p.thumb(xx, yy, c, if pinned { 5.9 } else { 4.3 + k * 1.2 }, k);
        }
        let y = b.bottom() - 68.;
        p.line(x, y, right, y, INK, 0.10, 1.);
        if let Some(tool) = self.curve_tool
            && tool != Tool::Menu
        {
            self.curve_bar(p, x, right, y, tool);
            return;
        }
        let fx = if wide { 116. } else { 101. };
        for (i, id) in [X, Y].into_iter().enumerate() {
            self.field(
                p,
                r(x + i as f32 * (fx + 7.), y + 16., fx, 36.),
                id,
                active && (id == Y || self.sel() > 0 && self.sel() + 1 < self.line().points.len()),
            );
        }
        self.btn(
            p,
            r(x + 2. * fx + 26., y + 16., 36., 36.),
            Id::Plus,
            "",
            "plus",
            PILL,
            active,
            "Insert point  ·  Ins",
        );
        self.btn(
            p,
            r(x + 2. * fx + 69., y + 16., 36., 36.),
            Id::Minus,
            "",
            "minus",
            PILL,
            active && self.sel() > 0 && self.sel() + 1 < self.line().points.len(),
            "Remove point  ·  Del",
        );
        if core {
            let open = self.curve_tool == Some(Tool::Menu);
            self.btn(
                p,
                r(right - 144., y + 16., 144., 36.),
                Id::CurveMenu,
                "Curve tools  ▾",
                "curve",
                if open { SELECT } else { PILL },
                active,
                "Smooth between two nodes, move the plateau or flatten right",
            );
            if open {
                self.curve_dropdown(p, right, y)
            }
        } else if self.expanded {
            self.btn(
                p,
                r(right - 150., y + 16., 150., 36.),
                Id::Mode(2),
                if self.e().d.mode == 2 {
                    "Curve selected"
                } else {
                    "Use fan curve"
                },
                "fan",
                if self.e().d.mode == 2 { SELECT } else { PILL },
                active,
                "Enable software fan control in the draft",
            )
        } else {
            p.text(
                r(right - 200., y + 14., 200., 40.),
                "Double-click to add a point",
                13.,
                false,
                DIM,
                2,
            );
        }
        if self.expanded {
            p.text(
                r(x + 385., y + 12., b.w - 590., 44.),
                if core {
                    "Double-click to add   ·   Scroll to zoom   ·   Esc to return"
                } else {
                    "Double-click to add   ·   Delete to remove"
                },
                13.,
                false,
                DIM,
                1,
            )
        }
    }
    fn monitor(&mut self, p: &Paint) {
        self.title(p, "Monitoring");
        let floating = crate::floating::active();
        self.btn(
            p,
            r(self.width - 318., 75., 168., 38.),
            Id::Detach,
            if floating {
                "Dock monitor"
            } else {
                "Detach monitor"
            },
            if floating { "dock" } else { "detach" },
            if floating { SELECT } else { PILL },
            true,
            "Open or close the floating monitor",
        );
        let (cols, count, rows) = (5, 10, 2);
        let cw = (self.width - 34.) / cols as f32;
        let rh = (self.height - 160.) / rows as f32;
        for i in 0..count {
            let b = r(
                24. + (i % cols) as f32 * cw,
                130. + (i / cols) as f32 * rh,
                cw - 14.,
                rh - 14.,
            );
            p.panel(b);
            let x = b.x + 17.;
            let w = b.w - 34.;
            let color = COLORS[i];
            p.text(r(x, b.y + 9., w, 28.), LABELS[i], 14., true, DIM, 0);
            let value = self.sample.val[i].map_or("—".into(), |a| a.to_string());
            p.text(
                r(x, b.y + 34., w, 34.),
                &format!("{} {}", value, gpu::UNITS[i]),
                21.,
                true,
                INK,
                0,
            );
            let high = self
                .history
                .iter()
                .filter_map(|s| s.val[i])
                .max()
                .unwrap_or(0);
            let peak = self.peaks[i];
            let graph = r(x, b.y + 75., w, b.h - 109.);
            for n in 0..=3 {
                let y = graph.y + graph.h * n as f32 / 3.;
                p.line(x, y, x + w, y, DIM, 0.16, 1.)
            }
            let trace = crate::charts::Trace::new(&self.history, i, graph, peak, 60, self.phase());
            for run in &trace.runs {
                p.area(run, graph.bottom(), graph.y, color);
                p.trace(run, color, 1.9);
            }
            if let Some((x, y)) = trace.tip {
                p.dot(x, y, 6., color, 0.14);
                p.dot(x, y, 3.1, color, 1.);
            }
            let seconds = self
                .history
                .len()
                .saturating_sub(1)
                .clamp(crate::charts::START_SPAN, 60);
            p.text(
                r(x, b.bottom() - 30., w, 24.),
                &format!("−{seconds} s"),
                12.,
                false,
                DIM,
                0,
            );
            p.text(
                r(x, b.bottom() - 30., w, 24.),
                &format!("Peak  {high} {}", gpu::UNITS[i]),
                12.,
                false,
                color,
                2,
            )
        }
    }
    fn gpu_identity(&self) -> Option<(&str, &str)> {
        self.board
            .as_ref()
            .map(|b| (b.name.as_str(), b.driver.as_str()))
            .or_else(|| {
                self.adapter
                    .as_ref()
                    .map(|(name, driver)| (name.as_str(), driver.as_str()))
            })
    }
    pub fn gpu_report(&self) -> String {
        let (name, driver) = self
            .gpu_identity()
            .unwrap_or(("Unavailable", "Unavailable"));
        let state = self
            .board
            .as_ref()
            .map_or_else(|| self.problem.clone(), |b| b.support_summary());
        let mut report = format!(
            "Ion {} · {name} · Driver {driver}\n{state}",
            env!("CARGO_PKG_VERSION")
        );
        if let Some(error) = &self.trial_error {
            report.push_str("\nLast trial · ");
            report.push_str(error);
        }
        if let Some(curve) = &self.curve_report {
            report.push_str(&format!(
                "\nV/F readback · {} samples · last two matched {}",
                curve.reads, curve.repeated
            ));
            for &(mv, prior, goal, got) in &curve.points {
                if goal.abs_diff(got) > CURVE_TOLERANCE_MHZ as u32 {
                    report.push_str(&format!(
                        "\n{mv} mV · prior {prior} · requested {goal} · reported {got} MHz"
                    ));
                }
            }
        }
        report
    }
    fn system(&mut self, p: &Paint) {
        self.title(p, "System information");
        let w = (self.width - 64.) / 2.;
        for i in 0..2 {
            let b = r(24. + i as f32 * (w + 16.), 131., w, self.height - 161.);
            p.panel(b);
            let x = b.x + 24.;
            p.icon(
                x + 12.,
                b.y + 34.,
                if i == 0 { "chip" } else { "monitor" },
                24.,
                ACC,
            );
            p.text(
                r(x + 35., b.y + 12., w - 76., 44.),
                if i == 0 { "Graphics" } else { "Computer" },
                19.,
                true,
                INK,
                0,
            );
            if i == 0 {
                self.btn(
                    p,
                    r(b.right() - 196., b.y + 18., 172., 34.),
                    Id::CopySupport,
                    "Copy GPU support",
                    "",
                    PILL,
                    true,
                    "Copy GPU support and the last trial error without device IDs",
                );
            }
            let labels = if i == 0 {
                ["GPU", "Display driver", "Video memory", "Renderer"]
            } else {
                [
                    "Processor",
                    "Physical memory",
                    "Motherboard",
                    "Operating system",
                ]
            };
            let values = if i == 0 {
                let (name, driver) = self
                    .gpu_identity()
                    .unwrap_or(("Unavailable", "Unavailable"));
                [
                    name.into(),
                    driver.into(),
                    if self.sample.total > 0 {
                        format!("{} MiB", self.sample.total)
                    } else {
                        "Unavailable".into()
                    },
                    format!("GPUI  ·  {}", p.adapter),
                ]
            } else {
                self.sys.clone()
            };
            for j in 0..4 {
                let y = b.y + 72. + j as f32 * ((b.h - 85.) / 4.).min(109.);
                p.line(x, y, b.right() - 24., y, INK, 0.10, 1.);
                p.text(r(x, y + 11., w - 48., 26.), labels[j], 14., false, DIM, 0);
                p.text(
                    r(x, y + 37., w - 48., 31.),
                    &values[j],
                    if values[j].len() > 40 { 14. } else { 16. },
                    true,
                    INK,
                    0,
                )
            }
        }
    }
    fn settings(&mut self, p: &Paint) {
        self.btn(
            p,
            r(24., 78., 38., 38.),
            Id::Back,
            "",
            "back",
            PILL,
            true,
            "Back",
        );
        p.text(r(75., 72., 320., 46.), "Settings", 25., true, INK, 0);
        let w = (self.width - 64.) / 2.;
        let b = r(24., 131., w, self.height - 161.);
        p.panel(b);
        p.text(r(47., 147., 250., 35.), "General", 19., true, INK, 0);
        use crate::updater::Phase;
        let update = self.updates.view.lock().unwrap().clone();
        for (i, name) in [
            "Start with Windows",
            "Start in system tray",
            "Check for updates daily",
            "Reduce motion",
        ]
        .into_iter()
        .enumerate()
        {
            let y = 198. + i as f32 * 58.;
            let on = if i == 2 {
                update.automatic
            } else {
                self.prefs.0[i]
            };
            let active = !(i == 2 && update.phase.busy() || i == 0 && self.dry);
            let (k, d) = self.target(Id::Toggle(i), r(40., y - 5., w - 32., 48.), name, active);
            p.text(
                r(47., y, w - 120., 38.),
                name,
                15.,
                true,
                if active { INK } else { FAINT },
                0,
            );
            let s = r(b.right() - 70., y + 6., 45., 25.);
            p.fill(
                s,
                13.,
                mix(if on { ACC } else { 0x343747 }, INK, k * 0.2),
                if active { 1. } else { 0.5 },
            );
            p.dot(
                s.x + if on { 32.5 } else { 12.5 },
                s.cy(),
                9. - d,
                if on { 0x10121b } else { INK },
                1.,
            );
            p.line(47., y + 47., b.right() - 20., y + 47., INK, 0.09, 1.);
        }
        p.text(r(47., 457., w - 44., 36.), "About Ion", 19., true, INK, 0);
        p.text(
            r(47., 500., w - 44., 26.),
            concat!("Version ", env!("CARGO_PKG_VERSION"), "   ·   Windows x64"),
            14.,
            false,
            DIM,
            0,
        );
        p.text(
            r(47., 531., w - 44., 26.),
            "Lightfall by David Haz   ·   Lucide icons",
            14.,
            false,
            DIM,
            0,
        );
        let v = update.version.as_deref().unwrap_or("");
        let busy = update.busy();
        let install = update.install_offered();
        let block = if install && !busy {
            self.update_block()
        } else {
            None
        };
        let mut status = match &update.phase {
            Phase::Idle => "".into(),
            Phase::Checking => "Checking GitHub…".into(),
            Phase::Current => "You’re up to date".into(),
            Phase::Available => format!("Ion {v} available"),
            Phase::Downloading(n, total) => format!("Downloading  {}%", 100 * n / (*total).max(1)),
            Phase::Verifying => "Verifying signature…".into(),
            Phase::Installing | Phase::Restarting => "Restarting Ion…".into(),
            Phase::Failed(e) | Phase::CheckFailed(e) => e.clone(),
        };
        let (id, label, tip) = if let Some(reason) = block {
            status = format!("Ion {v} available. {}", reason.reason());
            if reason == UpdateBlock::Capture {
                (Id::Update, "Saving profile…", reason.reason())
            } else {
                (Id::UpdateTuning, "Open Tuning", reason.reason())
            }
        } else if install {
            (
                Id::Update,
                "Update and restart",
                "Install the verified Windows release",
            )
        } else {
            (
                Id::CheckUpdate,
                "Check for updates",
                "Check GitHub for a new version",
            )
        };
        self.btn(
            p,
            r(47., 579., 184., 38.),
            id,
            label,
            "",
            if install && block.is_none() {
                PRIMARY
            } else {
                PILL
            },
            !busy && block != Some(UpdateBlock::Capture),
            tip,
        );
        self.btn(
            p,
            r(b.right() - 133., 579., 110., 38.),
            Id::Close,
            "Exit Ion",
            "",
            PILL,
            !update.phase.busy(),
            "Quit Ion and revert applied GPU changes",
        );
        let mut line = String::new();
        let mut y = 627.;
        for word in status.split_whitespace() {
            if p.measure(&format!("{line} {word}"), 13.) > w - 56. {
                p.text(r(47., y, w - 48., 22.), &line, 13., false, DIM, 0);
                y += 21.;
                line.clear();
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        p.text(r(47., y, w - 48., 22.), &line, 13., false, DIM, 0);
        let b = r(40. + w, 131., w, self.height - 161.);
        p.panel(b);
        let x = b.x + 23.;
        p.text(
            r(x, 147., w - 46., 35.),
            "Tuning safeguards",
            19.,
            true,
            INK,
            0,
        );
        for (i, (title, a, z)) in [
            (
                "Apply for 15 seconds",
                "Choose Keep within 15 seconds. Ion tries to revert",
                "on timeout, exit or loss of sensor data.",
            ),
            (
                "Temperature cutoff",
                "Ion tries to revert at the chosen temperature.",
                "This is a software limit while Ion is running.",
            ),
            (
                "Fan control",
                "Auto uses firmware. Fixed holds a speed. Curve",
                "follows GPU temperature. Both have safety floors.",
            ),
            (
                "Recovery limits",
                "A driver or PC freeze can prevent recovery.",
                "A successful trial does not prove stability.",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 192. + i as f32 * ((b.h - 180.) / 4.).min(100.);
            p.text(
                r(x, y, w - 46., 26.),
                title,
                15.,
                true,
                if i == 3 { SUN } else { ACC },
                0,
            );
            for (j, s) in [a, z].into_iter().enumerate() {
                p.text(
                    r(x, y + 27. + 20. * j as f32, w - 46., 21.),
                    s,
                    14.,
                    false,
                    DIM,
                    0,
                )
            }
        }
        let y = b.bottom() - 114.;
        p.line(x, y, b.right() - 23., y, INK, 0.09, 1.);
        let title = if let Some(i) = self.startup_slot {
            format!("Sign-in   ·   Profile {}", i + 1)
        } else if let Some(permit) = &self.eligible {
            format!("Sign-in   ·   Profile {}", permit.slot + 1)
        } else {
            "Sign-in tuning".to_string()
        };
        p.text(r(x, y + 12., w - 203., 36.), &title, 16., true, INK, 0);
        let on = self.startup_slot.is_some();
        let clean_start = self.board.as_ref().is_some_and(|b| b.clean_start());
        let label = if on { "Turn off" } else { "Enable…" };
        self.btn(
            p,
            r(b.right() - 134., y + 12., 111., 36.),
            Id::StartupProfile,
            label,
            "",
            if on { SELECT } else { PILL },
            !self.dry
                && (on || (clean_start || !self.startup_note.is_empty()) && self.session.is_none()),
            "Use a confirmed profile at Windows sign-in",
        );
        let (a, z) = if !self.startup_note.is_empty() {
            (self.startup_note.as_str(), "")
        } else if on {
            (
                "Requires stock settings at launch.",
                "Close other tuners and disable their startup tasks.",
            )
        } else if !clean_start {
            (
                "Sign-in tuning requires verified stock settings.",
                "Ion could not confirm them at launch.",
            )
        } else if !self.prefs.0[0] {
            (
                "Enable Start with Windows to use this option.",
                "Sign-in tuning is optional.",
            )
        } else if self.eligible.is_some() {
            (
                "Trial and restore verified.",
                "Enable to use this exact profile at sign-in.",
            )
        } else {
            (
                "From stock, apply a saved profile and choose Keep.",
                "Then choose Reset → Revert to previous settings.",
            )
        };
        p.text(r(x, y + 54., w - 46., 22.), a, 13., false, DIM, 0);
        p.text(r(x, y + 76., w - 46., 22.), z, 13., false, DIM, 0);
    }
    fn dialog(&mut self, p: &Paint, m: Modal) {
        let t = eased(self.panel_alpha);
        let checking = m == Modal::Review && self.reviewed.is_none();
        // The read-only check and guard launch use one continuous countdown panel.
        let m = if checking { Modal::Trial } else { m };
        let trial = m == Modal::Trial;
        let review = matches!(m, Modal::Review | Modal::Startup | Modal::TrialError);
        let refreshed = m == Modal::Review
            && self
                .reviewed
                .as_ref()
                .is_some_and(|r| r.refreshed(self.b()));
        let can_preview = m == Modal::TrialError && self.recovery_preview.is_some();
        let increase = self
            .reviewed
            .as_ref()
            .filter(|_| refreshed)
            .and_then(|r| r.increased_offset(self.b()));
        let h = if review { 345. } else { 245. };
        let b = r((self.width - 514.) * 0.5, (self.height - h) * 0.5, 514., h);
        p.fill(r(0., 0., self.width, self.height), 0., 0x020308, 0.68 * t);
        p.panel(b);
        let secs = self.session.as_ref().and_then(|s| s.until).map(|end| {
            end.saturating_duration_since(Instant::now())
                .as_secs_f32()
                .ceil() as u32
        });
        let title = match m {
            Modal::Startup => format!(
                "Apply profile {} at sign-in?",
                self.eligible.as_ref().map_or(0, |p| p.slot + 1)
            ),
            Modal::Quit => "Discard this draft?".to_string(),
            Modal::Replace => "Replace this draft?".into(),
            Modal::Overwrite => format!("Overwrite profile {}?", self.slot + 1),
            Modal::TrialError if self.restore_uncertain() => "Check your GPU settings".into(),
            Modal::TrialError => "Couldn’t apply settings".into(),
            Modal::Review => {
                if increase.is_some() {
                    "Review a higher clock offset".into()
                } else if self.dry {
                    "Rehearse a trial?".into()
                } else if refreshed {
                    "Review refreshed GPU settings".into()
                } else {
                    "Apply these GPU settings?".into()
                }
            }
            Modal::Trial => secs.map_or("Preparing changes…".into(), |v| {
                format!("Keep changes?   {v} s")
            }),
        };
        let x = b.x + 27.;
        let w = b.w - 54.;
        let y = b.y + 20.;
        p.text(r(x, y, w, 40.), &title, 22., true, INK, 0);
        let msg = match m {
            Modal::TrialError => {
                let error = self.trial_error.as_deref().unwrap_or_default();
                let mut lines = Vec::new();
                let mut line = String::new();
                for word in error.split_whitespace() {
                    let next = if line.is_empty() {
                        word.to_owned()
                    } else {
                        format!("{line} {word}")
                    };
                    if p.text_width(&next, 14.5, false) > w {
                        lines.push(line);
                        line = word.to_owned();
                    } else {
                        line = next;
                    }
                }
                lines.push(line);
                if lines.len() > 4 {
                    lines.truncate(3);
                    lines.push("Copy details for the full error.".into());
                }
                lines.resize(4, String::new());
                if self.restore_uncertain() {
                    lines.push("Verify the clocks, power limit and fans before continuing.".into());
                    lines.push("Tuning is paused until you reopen Ion.".into());
                } else if can_preview {
                    lines.push("The driver repeatedly reported lower clocks.".into());
                    lines.push("Preview the difference without starting another trial.".into());
                } else {
                    lines.push("Your draft is still here.".into());
                    lines.push(if error.contains("V/F at ") {
                        "Undo the last edit or adjust the affected section.".into()
                    } else {
                        "Review it before starting another trial.".into()
                    });
                }
                lines
            }
            Modal::Startup => vec![
                "Ion will apply this profile 10 seconds after launch".into(),
                "at Windows sign-in without asking you to press Keep.".into(),
                "Turn off startup tuning in other apps first.".into(),
                String::new(),
                "A confirmed trial cannot guarantee stability.".into(),
                "An interruption pauses automatic tuning at sign-in.".into(),
                "Turn this off in Settings to return to monitoring only.".into(),
            ],
            Modal::Review => {
                let d = &self.e().d;
                let caps = &self.b().caps;
                let mut clocks = Vec::new();
                if caps.core {
                    clocks.push(format!("Core {:+} MHz", d.v[CORE]));
                }
                if caps.memory {
                    clocks.push(format!("Memory {:+} MHz", d.v[MEM]));
                }
                if caps.boost {
                    clocks.push(format!("Boost {}%", d.v[VOLT]));
                }
                let mut limits = vec![format!("Cutoff {} °C", d.v[TEMP])];
                if caps.power {
                    limits.push(format!("Power {}%", d.v[POWER]));
                }
                if caps.fan {
                    limits.push(match d.mode {
                        1 => format!("Fans fixed at {}%", d.v[FAN]),
                        2 => "Fans on curve".into(),
                        _ => "Fans on Auto".into(),
                    });
                }
                let mut lines = vec![
                    if clocks.is_empty() {
                        "Clock offsets unchanged".into()
                    } else {
                        clocks.join("     ")
                    },
                    limits.join("     "),
                    if !caps.curve {
                        "V/F curve unavailable".into()
                    } else if let Some((count, mv, delta)) = self.reviewed.as_ref().map_or_else(
                        || self.b().curve_change(d),
                        |review| review.board.curve_change(&review.draft),
                    ) {
                        let points = if count == 1 { "point" } else { "points" };
                        format!(
                            "V/F · {count} {points} changed  ·  largest {delta:+} MHz at {mv} mV"
                        )
                    } else {
                        "V/F frequencies unchanged".into()
                    },
                    if checking {
                        "Reading current GPU settings…".into()
                    } else if !self.dry && crate::elevation::needed() {
                        "Windows will ask for permission to apply these settings.".into()
                    } else {
                        String::new()
                    },
                    if self.dry {
                        "Simulation only. The GPU stays unchanged.".into()
                    } else {
                        "Unstable tuning can freeze your PC or cause data loss.".into()
                    },
                    "Ion will try to restore after 15 s unless you confirm.".into(),
                    "A driver or system freeze can prevent restoration.".into(),
                ];
                if let Some((mv, prior, new)) = increase {
                    lines.truncate(3);
                    lines.push(format!(
                        "At {mv} mV the change goes from {prior:+} to {new:+} MHz."
                    ));
                    lines.push("Review the refreshed curve before applying.".into());
                    lines.push("This replaces the draft and clears its undo history.".into());
                    lines.push("No GPU settings will be written.".into());
                } else if refreshed && let Some(r) = &self.reviewed {
                    let note = r
                        .board
                        .plateau(&r.draft)
                        .filter(|_| r.draft.lines[0] != r.board.initial.lines[0])
                        .map(|i| {
                            let (mv, y) = r.draft.lines[0].points[i];
                            format!(
                                "Fresh readings   ·   Plateau {} MHz from {mv} mV",
                                y + r.draft.v[CORE]
                            )
                        })
                        .unwrap_or_else(|| "Updated using the latest driver readings.".into());
                    lines.insert(3, note);
                }
                lines
            }
            Modal::Trial => vec![
                if self.dry {
                    "Simulation only. No settings were written.".into()
                } else {
                    "Revert now if you notice artifacts or instability.".into()
                },
                "Choose Keep to use these settings while Ion runs.".into(),
                "Hiding Ion keeps them active. Exit Ion reverts them.".into(),
            ],
            Modal::Quit => vec![
                "Your unsaved changes will be lost.".into(),
                "Choose Cancel to return and save a profile.".into(),
            ],
            Modal::Replace => vec![
                "The selected profile will replace the current draft.".into(),
                "You can undo this change. The GPU stays unchanged.".into(),
            ],
            Modal::Overwrite => vec![
                "This replaces the saved settings in this slot.".into(),
                "Saving a profile leaves the GPU unchanged.".into(),
            ],
        };
        for (i, s) in msg.iter().enumerate() {
            p.text(
                r(x, y + 53. + i as f32 * 24., w, 24.),
                s,
                14.5,
                false,
                if i == 4 + usize::from(refreshed) {
                    SUN
                } else if refreshed && i == 3 {
                    ACC
                } else {
                    DIM
                },
                0,
            )
        }
        if m == Modal::TrialError {
            if can_preview {
                self.btn(
                    p,
                    r(b.x + 24., b.bottom() - 68., 140., 42.),
                    Id::PreviewReadback,
                    "Preview clocks",
                    "",
                    SELECT,
                    true,
                    "Compare lower readings with this draft without writing settings",
                );
            }
            let copied = self.notice == "GPU support details copied";
            self.btn(
                p,
                r(b.right() - 346., b.bottom() - 68., 145., 42.),
                Id::CopySupport,
                if copied { "Copied" } else { "Copy details" },
                if copied { "check" } else { "restore" },
                PILL,
                true,
                "Copy the error and GPU support details",
            );
        } else {
            self.btn(
                p,
                r(b.right() - 323., b.bottom() - 68., 120., 42.),
                Id::Cancel,
                if trial && secs.is_some() {
                    "Revert"
                } else {
                    "Cancel"
                },
                "",
                PILL,
                true,
                "Cancel",
            );
        }
        let ok = match m {
            Modal::TrialError => "Back to draft",
            Modal::Review if increase.is_some() => "Review in editor",
            Modal::Startup => "Enable at sign-in",
            Modal::Review if self.dry => "Rehearse",
            Modal::Review => "Apply",
            Modal::Trial => "Keep",
            Modal::Overwrite => "Overwrite",
            Modal::Replace => "Load draft",
            Modal::Quit => "Discard",
        };
        self.btn(
            p,
            r(b.right() - 190., b.bottom() - 68., 163., 42.),
            Id::Ok,
            ok,
            "",
            PRIMARY,
            !checking && (!trial || secs.is_some_and(|s| s > 0)),
            ok,
        );
        if t < 1. {
            p.fill(b, 22., 0x0b0d15, 1. - t)
        }
    }
}
impl App {
    fn overview_panel(&self) -> R {
        let w = self.width;
        let h = self.height;
        let size = (w - 108.).min(1176.);
        let height = (h - 286.).clamp(398., 628.);
        let top = (h - height + 83.) * 0.5;
        r((w - size) / 2., top, size, height)
    }
    fn dashboard(&mut self, p: &Paint) {
        let boxx = self.overview_panel();
        let (w, top, size) = (self.width, boxx.y, boxx.w);
        let identity = self.gpu_identity();
        let name = identity.map_or("Graphics processor", |(name, _)| name);
        p.text(r(0., top - 112., w, 52.), name, 31., true, INK, 1);
        let subtitle = identity.map_or_else(
            || self.problem.clone(),
            |(_, driver)| {
                if self.sample.total > 0 {
                    format!(
                        "{} GB VRAM    ·    Driver {driver}",
                        (self.sample.total as f32 / 1024.).round()
                    )
                } else {
                    format!("Driver {driver}")
                }
            },
        );
        p.text(r(0., top - 60., w, 26.), &subtitle, 15., false, 0xb8bbcd, 1);
        p.panel(boxx);
        let x = boxx.x + 34.;
        let y = top + 25.;
        let right = boxx.right() - 34.;
        let idx = self.metric;
        let c = if idx == 4 { ACC } else { COLORS[idx] };
        let title = if idx == 4 { "GPU usage" } else { LABELS[idx] };
        p.text(r(x, y, 200., 28.), title, 16., true, 0xc1c3d1, 0);
        let v = self.sample.val[idx].map_or("—".into(), |v| v.to_string());
        let fs = 49.;
        p.text(r(x - 2., y + 26., 280., 65.), &v, fs, true, INK, 0);
        let n = p.measure(&v, fs);
        p.text(
            r(x + n + 4., y + 43., 100., 42.),
            gpu::UNITS[idx],
            24.,
            true,
            c,
            0,
        );
        let live = self.ready && self.sample.val.iter().any(Option::is_some);
        let state = if self.dry {
            "Rehearsal"
        } else if self.session.is_some() {
            "Applied"
        } else if live {
            "Live"
        } else {
            "Offline"
        };
        let color = if self.dry {
            SUN
        } else if live {
            LIME
        } else {
            PINK
        };
        let tx = right - p.measure(state, 14.);
        p.dot(tx - 13., y + 14., 7., color, 0.1);
        p.dot(tx - 13., y + 14., 3.8, color, 1.);
        p.text(
            r(tx - 2., y, right - tx + 4., 28.),
            state,
            14.,
            true,
            color,
            1,
        );
        let bottom = boxx.bottom() - 117.;
        let chart = r(x, y + 105., right - x - 55., bottom - y - 156.);
        let span = self
            .history
            .len()
            .saturating_sub(1)
            .clamp(crate::charts::START_SPAN, 60);
        let nt = 4;
        let peak = self.peaks[idx].max(if idx == 4 { 50 } else { 100 });
        let tick = if peak == 50 && chart.h > 200. {
            5
        } else if chart.h > 200. && peak % 4 == 0 {
            4
        } else {
            2
        };
        for i in 0..=tick {
            let y = chart.bottom() - chart.h * i as f32 / tick as f32;
            p.line(x, y, chart.right(), y, 0xb2b5d5, 0.115, 1.);
            p.text(
                r(chart.right() + 5., y - 13., 50., 26.),
                &format!(
                    "{}{}",
                    peak * i / tick,
                    if gpu::UNITS[idx] == "%" { "%" } else { "" }
                ),
                12.,
                false,
                DIM,
                2,
            )
        }
        for i in 0..=nt {
            let elapsed = span - (span * i + nt / 2) / nt;
            let t = chart.right() - chart.w * elapsed as f32 / span as f32;
            let label = if i == nt {
                "Now".into()
            } else if i == 0 {
                format!("{span}s ago")
            } else {
                format!("{elapsed}s")
            };
            p.text(
                r(
                    t - if i == 0 {
                        0.
                    } else if i == nt {
                        60.
                    } else {
                        30.
                    },
                    chart.bottom() + 7.,
                    60.,
                    24.,
                ),
                &label,
                12.5,
                false,
                DIM,
                if i == 0 {
                    0
                } else if i == nt {
                    2
                } else {
                    1
                },
            );
        }
        self.target(Id::Series, chart, "History", true);
        let trace = crate::charts::Trace::new(&self.history, idx, chart, peak, 60, self.phase());
        for run in &trace.runs {
            p.area(run, chart.bottom(), chart.y, c);
            p.trace(run, c, 2.4);
        }
        if let Some((x, y)) = trace.tip {
            p.dot(x, y, 9., c, 0.14);
            p.dot(x, y, 4.6, c, 1.);
            p.dot(x, y, 2., INK, 1.);
        }
        if self.hot == Id::Series {
            let distance = |x: f32| (self.mouse.0 - x).abs();
            if let Some(&(i, v, (sx, sy))) = trace
                .samples
                .iter()
                .min_by(|a, b| distance(a.2.0).total_cmp(&distance(b.2.0)))
                && distance(sx) <= chart.w / span as f32 * 0.65
            {
                p.line(sx, chart.y, sx, chart.bottom(), c, 0.35, 1.);
                p.dot(sx, sy, 4., c, 1.);
                let b = r(
                    (sx - 76.).clamp(x, chart.right() - 152.),
                    if sy > chart.y + 52. {
                        sy - 47.
                    } else {
                        sy + 13.
                    },
                    152.,
                    32.,
                );
                p.fill(b, 16., 0x242734, 1.);
                p.edge(b, 16., c, 0.6);
                p.text(
                    b,
                    &format!("−{i}s  ·  {v} {}", gpu::UNITS[idx]),
                    13.,
                    true,
                    INK,
                    1,
                )
            }
        }
        p.line(x, bottom, right, bottom, INK, 0.12, 1.);
        let cw = (size - 30.) / 7.;
        for (j, (i, icon)) in [
            (4, "usage"),
            (0, "clock"),
            (1, "memory"),
            (2, "bolt"),
            (3, "therm"),
            (5, "power"),
            (6, "fan"),
        ]
        .into_iter()
        .enumerate()
        {
            let bx = boxx.x + 15. + cw * j as f32;
            let b = r(bx + 3., bottom + 15., cw - 6., 86.);
            let (k, d) = self.target(Id::Metric(i), b, LABELS[i], true);
            let c = if i == 4 { ACC } else { COLORS[i] };
            let selected = eased(self.anim[&Id::Metric(i)].selected);
            p.fill(
                b,
                15.,
                c,
                0.09 * selected + (1. - selected) * (0.05 * k + 0.05 * d),
            );
            if j > 0 {
                p.line(bx, bottom + 31., bx, bottom + 86., INK, 0.09, 1.)
            }
            let mut name = LABELS[i];
            if cw < 156. && i == 1 {
                name = "Memory"
            }
            if cw < 156. && i == 2 {
                name = "Voltage"
            }
            if cw < 133. && i == 3 {
                name = "Temp"
            }
            let left = b.cx() - (p.text_width(name, 14., false) + 26.) / 2.;
            p.icon(left + 9., b.y + 25., icon, 18., c);
            p.text(
                r(left + 26., b.y + 11., cw - 26., 28.),
                name,
                14.,
                false,
                0xc0c4d5,
                0,
            );
            let v = self.sample.val[i].map_or("—".into(), |n| n.to_string());
            let u = gpu::UNITS[i];
            let fs = if cw < 133. { 19. } else { 23. };
            let n = p.measure(&v, fs);
            let m = p.text_width(u, 13.5, false);
            let a = b.cx() - (n + 5. + m) / 2.;
            p.text(r(a, b.y + 37., n + 3., 36.), &v, fs, true, INK, 0);
            p.text(
                r(a + n + 5., b.y + 44., m + 4., 28.),
                u,
                13.5,
                false,
                DIM,
                0,
            )
        }
    }
}

#[test]
fn pill_retargets_from_screen_position_and_respects_reduced_motion() {
    use std::time::Duration;
    let now = Instant::now();
    let mut pill = Selection::default();
    let rail = r(0., 0., 320., 42.);
    let a = r(3., 3., 186., 36.);
    let b = r(189., 3., 116., 36.);
    assert_eq!(pill.position(rail, a, now, true), a);
    assert_eq!(pill.position(rail, b, now, true), a);
    let mid = now + Duration::from_millis(60);
    let v = pill.position(rail, b, mid, true);
    assert!(v.x > a.x && v.x < b.x && v.w < b.w.max(a.w) && v.w > b.w);
    assert_eq!(pill.position(rail, a, mid, true), v);
    assert_eq!(
        pill.position(rail, a, mid + Duration::from_millis(181), true),
        a
    );
    assert_eq!(pill.position(rail, b, mid, false), b);
    assert_eq!(pill.position(rail.inset(2.), a, mid, true), a);
}
