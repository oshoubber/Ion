//! One trim per stable minimize. A quick minimize/restore never evicts working pages.
use std::time::{Duration, Instant};
use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};

#[derive(Default)]
pub enum Minimize {
    #[default]
    Visible,
    Waiting(Instant),
    Trimmed,
}

impl Minimize {
    fn advance(&mut self, minimized: bool, now: Instant) -> bool {
        if !minimized {
            *self = Self::Visible;
            return false;
        }
        match self {
            Self::Visible => *self = Self::Waiting(now),
            Self::Waiting(since)
                if now.saturating_duration_since(*since) >= Duration::from_millis(380) =>
            {
                *self = Self::Trimmed;
                return true;
            }
            _ => (),
        }
        false
    }
    pub fn tick(&mut self, minimized: bool) {
        if self.advance(minimized, Instant::now()) {
            // Both sentinel values request a one-time trim of this process only.
            // A failure just leaves Windows in charge of paging as usual.
            unsafe {
                let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
            }
        }
    }
}
#[test]
fn trim_once_after_settling_and_rearm_only_on_restore() {
    let mut s = Minimize::default();
    let t = Instant::now();
    let at = |ms| t + Duration::from_millis(ms);
    assert!(!s.advance(false, t));
    assert!(!s.advance(true, at(10)));
    assert!(!s.advance(false, at(120)));
    assert!(!s.advance(true, at(500)));
    assert!(!s.advance(true, at(700)));
    assert!(s.advance(true, at(900)));
    assert!(!s.advance(true, at(60000)));
    assert!(!s.advance(false, at(61000)));
    assert!(!s.advance(true, at(62000)));
    assert!(s.advance(true, at(62500)));
}
