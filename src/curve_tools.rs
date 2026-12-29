//! Draft-only voltage curve tools. Smoothing is a single undoable edit.
use crate::{
    app::{App, Edit, Id, snap_mhz},
    model::*,
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tool {
    Menu,
    Pick,
    Readback,
    Plateau { mv: i32 },
}

pub struct Preview {
    pub edit: Edit,
    pub blocked: Option<String>,
    pub comparison: (i32, i32, i32),
}

impl Board {
    /// A failed trial can inform a new draft, never a second automatic write.
    /// Only use repeated lower readings on explicitly edited bins. Leave the
    /// driver's other bins, the voltage grid and all sliders alone.
    pub(crate) fn readback_preview(
        &self,
        edit: &Edit,
        report: &crate::guard::CurveReport,
    ) -> Option<Preview> {
        let d = &edit.d;
        if !self.caps.curve
            || d.stock
            || d.source.is_some()
            || d.v[CORE] != self.initial.v[CORE]
            || d.v[VOLT] != self.initial.v[VOLT]
            || !report.repeated
            || report.reads != 4
            || report.points.len() != self.base.len()
        {
            return None;
        }
        let mut targets = Vec::with_capacity(self.base.len());
        let mut comparison = (0, 0, 0);
        for (&(x, old), &(mv, prior, goal, got)) in self.base.iter().zip(&report.points) {
            let requested = self.freq(d, x);
            if x != mv || !(100..=4000).contains(&got) {
                return None;
            }
            let mismatch = goal.abs_diff(got) > CURVE_TOLERANCE_MHZ as u32;
            if mismatch && (got >= goal || got == prior || goal == prior || goal != requested) {
                return None;
            }
            let new = if goal != prior && requested == goal && requested != old {
                got.min(goal)
            } else {
                requested
            };
            if requested - new > comparison.1 - comparison.2 {
                comparison = (x, requested, new);
            }
            targets.push((x, new));
        }
        if comparison.1 - comparison.2 <= CURVE_TOLERANCE_MHZ {
            return None;
        }
        let mut preview = edit.clone();
        preview.d = self.fit_driver_targets(d, &targets).ok()?;
        preview.selected[0] = preview.d.lines[0].nearest(comparison.0);
        Some(Preview {
            edit: preview,
            blocked: None,
            comparison,
        })
    }

    /// Keep the editor's sparse handles where possible, adding only the anchors
    /// needed to reproduce an exact target at *every* driver voltage.
    pub(crate) fn fit_driver_targets(
        &self,
        d: &Draft,
        targets: &[(i32, i32)],
    ) -> Result<Draft, String> {
        if !self.caps.curve
            || !targets
                .iter()
                .map(|p| p.0)
                .eq(self.base.iter().map(|p| p.0))
            || targets.iter().any(|p| !(100..=4000).contains(&p.1))
        {
            return Err("Invalid driver curve.".into());
        }
        if let Some(pair) = targets.windows(2).find(|p| p[0].1 > p[1].1) {
            return Err(format!(
                "Curve drops at {} mV. Review the adjacent points.",
                pair[1].0
            ));
        }
        let mut candidate = d.clone();
        let relative: Vec<_> = targets.iter().map(|&(x, y)| (x, y - d.v[CORE])).collect();
        self.fit_section(&mut candidate, 0, i32::MAX, &relative, 0);
        self.plan(&candidate)?;
        if targets.iter().any(|&(x, y)| self.freq(&candidate, x) != y) {
            return Err("Could not preserve every voltage point. Review the draft.".into());
        }
        Ok(candidate)
    }

    /// Return the start of a true, terminal flat section. Ignore idle flats.
    pub fn plateau(&self, d: &Draft) -> Option<usize> {
        let p = &d.lines[0].points;
        let top = p.last()?.1;
        let i = p.iter().position(|v| v.1 == top)?;
        if i == 0 || i + 1 == p.len() {
            return None;
        }
        Some(i)
    }

    /// Fit a monotone quadratic to the samples between pinned nodes. This
    /// estimates the curve shape only. It makes no stability assumptions.
    pub fn initial_bend(&self, d: &Draft, first: i32, second: i32) -> i32 {
        let (left, right) = (first.min(second), first.max(second));
        let a = self.freq(d, left);
        let rise = (self.freq(d, right) - a) as f64;
        let (mut dot, mut norm) = (0., 0.);
        for &(x, _) in &self.base {
            if x <= left || x >= right {
                continue;
            }
            let t = (x - left) as f64 / (right - left) as f64;
            let weight = rise * t * (1. - t);
            dot += weight * ((self.freq(d, x) - a) as f64 - rise * t);
            norm += weight * weight;
        }
        if norm == 0. {
            return 0;
        }
        (100. * dot / norm).round().clamp(-100., 100.) as i32
    }

    pub fn plateau_step(&self, d: &Draft, mv: i32, dir: i32) -> Option<i32> {
        let i = self.plateau(d)?;
        let (lo, hi) = d.lines[0].xlim(i);
        let index = self.base.binary_search_by_key(&mv, |p| p.0).ok()?;
        let x = self
            .base
            .get(index.checked_add_signed(dir.signum() as isize)?)?
            .0;
        (lo..=hi).contains(&x).then_some(x)
    }

    /// Replace a single interval, sampling at the board's real voltage bins.
    /// Keep existing handles and add just enough to reproduce the new shape
    /// between them. No handle outside [left,right] changes.
    fn fit_section(
        &self,
        d: &mut Draft,
        left: i32,
        right: i32,
        targets: &[(i32, i32)],
        tolerance: i32,
    ) {
        let core = d.v[CORE];
        for (x, y) in &mut d.lines[0].points {
            if *x > left
                && *x < right
                && let Ok(i) = targets.binary_search_by_key(x, |p| p.0)
            {
                *y = targets[i].1;
            }
        }
        for _ in 0..targets.len() {
            let Some((x, y, err)) = targets
                .iter()
                .map(|&(x, y)| (x, y, (self.freq(d, x) - core - y).abs()))
                .max_by_key(|p| p.2)
            else {
                break;
            };
            if err <= tolerance {
                break;
            }
            d.lines[0].add(x, y);
        }
    }

    pub fn segment(
        &self,
        d: &Draft,
        first: i32,
        second: i32,
        bend: i32,
        step: i32,
    ) -> Result<Draft, String> {
        let left = first.min(second);
        let right = first.max(second);
        let points = &d.lines[0].points;
        let height = |x| {
            points
                .iter()
                .find(|p| p.0 == x)
                .map(|p| p.1)
                .ok_or("Select two nodes")
        };
        let a = height(left)?;
        let b = height(right)?;
        if left == right {
            return Err("Choose a different endpoint.".into());
        }
        if a == b {
            return Err("These nodes are level. Choose a rising section.".into());
        }
        let k = bend.clamp(-100, 100) as f64 / 100.;
        let targets: Vec<_> = self
            .base
            .iter()
            .filter(|p| p.0 > left && p.0 < right)
            .map(|&(x, _)| {
                let t = (x - left) as f64 / (right - left) as f64;
                // The derivative 1 + k(1 - 2t) is nonnegative for every bend.
                let height = a + ((b - a) as f64 * (t + k * t * (1. - t))).round() as i32;
                (x, snap_mhz(a, height, step).clamp(a, b))
            })
            .collect();
        if targets.is_empty() {
            return Err("No voltage steps between these nodes. Pick a wider section.".into());
        }
        let mut out = d.clone();
        self.fit_section(&mut out, left, right, &targets, 2);
        Ok(out)
    }

    /// Prefer a single smooth arc. Across a long flat section followed by
    /// a steep climb this can request large offsets far from the climb.
    /// In that case round local corners instead, without moving flat runs.
    pub fn smooth_segment(
        &self,
        d: &Draft,
        first: i32,
        second: i32,
        step: i32,
    ) -> Result<Draft, String> {
        let bend = self.initial_bend(d, first, second);
        let fitted = self.segment(d, first, second, bend, step)?;
        if self.plan(&fitted).is_ok() {
            return Ok(fitted);
        }
        // Never try to repair unrelated invalid settings while smoothing.
        self.plan(d)?;
        let (left, right) = (first.min(second), first.max(second));
        let samples: Vec<_> = self
            .base
            .iter()
            .filter(|p| (left..=right).contains(&p.0))
            .map(|&(x, _)| (x, self.freq(d, x) - d.v[CORE]))
            .collect();
        // Sample the line between neighbors at the actual voltage, since
        // driver bins are not uniformly spaced. Moving at most halfway
        // toward it prevents neighbors passing each other. Quantize the
        // delta toward zero so reducing the blend never enlarges an edit.
        for divisor in [2, 4, 8, 16, 32, 64, 128, 256, 512, 1024, 2048, 4096] {
            let targets: Vec<_> = samples
                .windows(3)
                .map(|w| {
                    let [(l, a), (x, y), (r, b)] = [w[0], w[1], w[2]];
                    if a == y || y == b {
                        return (x, y);
                    }
                    let error = (b - a) * (x - l) - (y - a) * (r - l);
                    let dy = error / (r - l) / divisor / step * step;
                    (x, y + dy)
                })
                .collect();
            if targets.iter().zip(&samples[1..]).all(|(a, b)| a == b) {
                break;
            }
            let mut candidate = d.clone();
            self.fit_section(&mut candidate, left, right, &targets, 0);
            if self.plan(&candidate).is_ok() {
                return Ok(candidate);
            }
        }
        Err("No change within limits. Try a shorter section.".into())
    }

    pub fn move_plateau(&self, d: &Draft, mv: i32) -> Result<Draft, String> {
        let i = self
            .plateau(d)
            .ok_or("Use Flatten right to create a plateau first.")?;
        let p = &d.lines[0].points;
        let (lo, hi) = d.lines[0].xlim(i);
        if !(lo..=hi).contains(&mv) || self.base.binary_search_by_key(&mv, |p| p.0).is_err() {
            return Err("Choose a voltage step between the neighboring nodes.".into());
        }
        let mut out = d.clone();
        let from = p[i].0;
        if mv == from {
            return Ok(out);
        }
        let left = p[i - 1].0;
        // Shift the start of the plateau while preserving the shape of the
        // approach. The previous handle and the entire ceiling stay fixed.
        let raw = Line {
            points: self
                .base
                .iter()
                .filter(|p| p.0 >= left && p.0 <= from)
                .map(|&(x, _)| (x, self.freq(d, x) - d.v[CORE]))
                .collect(),
        };
        let targets: Vec<_> = self
            .base
            .iter()
            .filter(|p| p.0 > left && p.0 < mv)
            .map(|&(x, _)| {
                let numer = (x - left) * (from - left);
                let denom = mv - left;
                let v = left + numer / denom;
                let y = raw.at(v)
                    + ((raw.at(v + 1) - raw.at(v)) as f64 * (numer % denom) as f64 / denom as f64)
                        .round() as i32;
                (x, y)
            })
            .collect();
        out.lines[0].points[i].0 = mv;
        self.fit_section(&mut out, left, mv, &targets, 2);
        Ok(out)
    }
}

impl App {
    pub fn dismiss_curve_tools(&mut self) {
        self.curve_tool = None;
        self.curve_preview = None;
        self.focus = Id::None;
        self.tool = false;
    }
    fn preview_plateau(&mut self, selected: i32) {
        let mut edit = self.e().clone();
        let draft = match self.b().move_plateau(&edit.d, selected) {
            Ok(d) => d,
            Err(e) => {
                self.say(e);
                return;
            }
        };
        let blocked = self.b().plan(&draft).err();
        let comparison = self
            .b()
            .base
            .iter()
            .map(|&(mv, _)| {
                let old = self.b().freq(&edit.d, mv);
                let new = self.b().freq(&draft, mv);
                (mv, old, new)
            })
            .max_by_key(|&(mv, old, new)| ((new - old).abs(), mv == selected))
            .unwrap();
        edit.d = draft;
        edit.selected[0] = edit.d.lines[0].nearest(selected);
        self.curve_tool = Some(Tool::Plateau { mv: selected });
        self.curve_preview = Some(Preview {
            edit,
            blocked,
            comparison,
        });
        if !self.notice.contains("unverified") {
            self.notice.clear();
        }
    }
    /// Finish a two-click edit in place. Keep the original selection by
    /// voltage because fitting can insert intermediate driver points.
    fn smooth_between(&mut self, other: i32) {
        let first = self.val(X);
        let before = self.e().clone();
        let board = self.b();
        let draft = match board.smooth_segment(&before.d, first, other, self.step) {
            Ok(d) => d,
            Err(e) => {
                self.say(e);
                return;
            }
        };
        let (left, right) = (first.min(other), first.max(other));
        let changed = board
            .base
            .iter()
            .filter(|(v, _)| *v > left && *v < right)
            .map(|&(v, _)| (v, board.freq(&draft, v) - board.freq(&before.d, v)))
            .max_by_key(|(_, delta)| delta.abs());
        self.dismiss_curve_tools();
        let Some((mv, delta)) = changed.filter(|(_, delta)| *delta != 0) else {
            self.say("Already smooth at this step size.");
            return;
        };
        let edit = self.edit.as_mut().unwrap();
        edit.samples.retain(|&x| x != first && x != other);
        for &(x, _) in &draft.lines[0].points {
            if x > left
                && x < right
                && before.d.lines[0]
                    .points
                    .binary_search_by_key(&x, |p| p.0)
                    .is_err()
            {
                edit.samples.push(x);
            }
        }
        edit.selected[0] = draft.lines[0].nearest(first);
        edit.d = draft;
        self.remember(before);
        self.say(format!("Smoothed  ·  {delta:+} MHz at {mv} mV"));
    }
    pub fn curve_action(&mut self, id: Id) {
        if self.tab != 0
            || !self.board.as_ref().is_some_and(|b| b.caps.curve)
            || self.page != 0
            || self.edit.is_none()
            || self.session.is_some()
            || self.modal.is_some()
        {
            return;
        }
        self.focus = Id::None;
        match id {
            Id::CurveMenu => {
                if self.curve_tool.is_some() {
                    self.dismiss_curve_tools()
                } else {
                    self.curve_tool = Some(Tool::Menu)
                }
            }
            Id::Shape => {
                self.curve_tool = Some(Tool::Pick);
                self.curve_preview = None;
            }
            Id::Endpoint(i) if self.curve_tool == Some(Tool::Pick) => {
                if let Some(&(other, _)) = self.line().points.get(i) {
                    self.smooth_between(other)
                }
            }
            Id::MovePlateau => {
                if let Some(i) = self.b().plateau(&self.e().d) {
                    self.preview_plateau(self.line().points[i].0)
                }
            }
            Id::ToolStep(dir) => {
                if let Some(Tool::Plateau { mv }) = self.curve_tool
                    && let Some(next) = self.b().plateau_step(&self.e().d, mv, dir)
                {
                    self.preview_plateau(next)
                }
            }
            Id::UseCurve => {
                if self
                    .curve_preview
                    .as_ref()
                    .is_some_and(|v| v.blocked.is_none() && v.edit.d != self.e().d)
                {
                    let candidate = self.curve_preview.take().unwrap().edit;
                    if let Err(e) = self.b().plan(&candidate.d) {
                        self.say(e);
                        self.dismiss_curve_tools();
                        return;
                    }
                    let old = self.edit.replace(candidate).unwrap();
                    self.remember(old);
                    self.dismiss_curve_tools();
                }
            }
            Id::CancelCurve => self.dismiss_curve_tools(),
            _ => {}
        }
    }
}
