//! Presentation only. Every label and tooltip still comes from a sensor sample.
use crate::{gpu::Sample, paint::R};
use std::collections::VecDeque;
type Point = (f32, f32);

// A four-second startup scale sweeps a quarter of the panel per reading.
// Start at 20 seconds, then extend the visible window smoothly to a minute.
pub const START_SPAN: usize = 20;

pub fn changing(samples: &VecDeque<Sample>, channels: std::ops::Range<usize>) -> bool {
    samples
        .iter()
        .skip(1)
        .any(|s| s.val[channels.clone()] != samples[0].val[channels.clone()])
}

// Leave headroom. Only shrink after the high reading has left the visible
// window and the next lower scale can accommodate the whole trace.
pub fn ceiling(samples: &VecDeque<Sample>, channel: usize, previous: i32) -> i32 {
    let high = samples
        .iter()
        .filter_map(|s| s.val[channel])
        .max()
        .unwrap_or(0);
    let (min, step) = match channel {
        0 => (3000, 500),
        1 => (16000, 2000),
        2 => (1200, 200),
        4 => (50, 50),
        5 => (100, 100),
        7 => (1000, 500),
        8 => (4096, 4096),
        _ => (100, 100),
    };
    let next = min.max((high + step - 1) / step * step);
    if next < previous && high > next * 9 / 10 {
        previous
    } else {
        next
    }
}

#[derive(Default, Debug)]
pub struct Trace {
    pub runs: Vec<Vec<Point>>,
    pub tip: Option<Point>,
    pub samples: Vec<(usize, i32, Point)>,
}
impl Trace {
    /// Keep one outgoing sample beyond the window. Clip both ends of the
    /// scrolling trace in parameter space, before applying the easing.
    pub fn new(
        history: &VecDeque<Sample>,
        channel: usize,
        plot: R,
        peak: i32,
        slots: usize,
        phase: f32,
    ) -> Self {
        let mut trace = Self::default();
        let Some(last) = history.len().checked_sub(1) else {
            return trace;
        };
        let t = phase.clamp(0., 1.);
        let span = (last as f32 - 1. + t).clamp(slots.min(START_SPAN) as f32, slots as f32);
        let dx = plot.w / span;
        let y = |v: i32| plot.bottom() - plot.h * (v as f32 / peak.max(1) as f32).clamp(0., 1.);
        let mut run = Vec::with_capacity(5 * slots + 2);
        let mut prior: Option<Point> = None;
        for (i, sample) in history
            .iter()
            .enumerate()
            .skip(last.saturating_sub(slots + 1))
        {
            let Some(v) = sample.val[channel] else {
                if !run.is_empty() {
                    trace.runs.push(std::mem::take(&mut run))
                }
                prior = None;
                continue;
            };
            let age = last - i;
            let x = plot.right() - (age as f32 - 1. + t) * dx;
            let end = (x.min(plot.right()), y(v));
            if let Some((ax, ay)) = prior {
                let lo = ((plot.x - ax) / dx).clamp(0., 1.);
                let hi = if i == last { t } else { 1. };
                if hi > lo {
                    let position = |u: f32| {
                        (
                            (ax + dx * u).clamp(plot.x, plot.right()),
                            ay + (end.1 - ay) * u * u * (3. - 2. * u),
                        )
                    };
                    if run.is_empty() {
                        run.push(position(lo));
                    }
                    if (ay - end.1).abs() > 0.001 {
                        let divisions =
                            ((dx.min((ay - end.1).abs()) / 3.).ceil() as usize).clamp(5, 32);
                        for k in 1..divisions {
                            let u = k as f32 / divisions as f32;
                            if u > lo && u < hi {
                                run.push(position(u))
                            }
                        }
                    }
                    run.push(if i == last {
                        (plot.right(), position(hi).1)
                    } else {
                        end
                    });
                }
            } else if x >= plot.x {
                run.push(end)
            }
            prior = Some((x, end.1));
            if i == last {
                trace.tip = run.last().copied();
            }
            if x >= plot.x - 0.001 {
                // Follow the visible tip while the label reports its real reading.
                trace.samples.push((age, v, trace.tip.unwrap_or(end)));
            }
        }
        if !run.is_empty() {
            trace.runs.push(run)
        }
        trace
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::r;
    fn sample(v: Option<i32>) -> Sample {
        let mut s = Sample::default();
        s.val[0] = v;
        s
    }
    fn trace(data: &VecDeque<Sample>, t: f32) -> Trace {
        Trace::new(data, 0, r(0., 0., 100., 100.), 100, 4, t)
    }
    #[test]
    fn startup_uses_a_calm_time_scale() {
        let data = VecDeque::from([sample(Some(20)), sample(Some(90))]);
        let trace = Trace::new(&data, 0, r(0., 0., 1000., 100.), 100, 60, 0.5);
        assert_eq!(trace.runs[0][0].0, 975.);
        assert_eq!(trace.samples.last().unwrap().2, trace.tip.unwrap());
        assert_eq!(trace.samples.last().unwrap().1, 90);
    }
    #[test]
    fn interpolates_tip_but_keeps_real_values() {
        let history = VecDeque::from([sample(Some(0)), sample(Some(100))]);
        assert_eq!(trace(&history, 0.).tip, Some((100., 100.)));
        let frame = trace(&history, 0.25);
        assert_eq!(frame.tip, Some((100., 84.375)));
        assert_eq!(frame.samples.last().unwrap().1, 100);
        assert_eq!(trace(&history, 1.).tip, Some((100., 0.)));
    }
    #[test]
    fn rollover_is_continuous_and_clipped() {
        let mut history = (0..6)
            .map(|x| sample(Some(x * 10)))
            .collect::<VecDeque<_>>();
        let end = trace(&history, 1.);
        history.pop_front();
        history.push_back(sample(Some(60)));
        let start = trace(&history, 0.);
        assert_eq!(end.runs, start.runs);
        let frame = trace(&history, 0.5);
        assert_eq!(frame.runs[0][0], (0., 85.));
        assert!(frame.runs[0].windows(2).all(|p| p[0].0 < p[1].0));
    }
    #[test]
    fn no_bridging_unavailable_readings() {
        let mut history = [Some(10), Some(20), None, Some(70), Some(50)]
            .map(sample)
            .into();
        let frame = trace(&history, 0.5);
        assert_eq!(frame.runs.len(), 2);
        assert_eq!(frame.samples.len(), 4);
        history.push_back(sample(None));
        assert_eq!(trace(&history, 1.).tip, None);
    }
}
