//! Public NVML P0 offsets for boards without an editable V/F table.
#[cfg(not(feature = "rehearsal"))]
use crate::gpu::Card;
#[cfg(any(test, not(feature = "rehearsal")))]
use crate::gpu::Fallible;
#[cfg(not(feature = "rehearsal"))]
use crate::gpu::{check, nvml};
#[cfg(not(feature = "rehearsal"))]
use windows::{Win32::System::LibraryLoader::GetProcAddress, core::PCSTR};

// nvmlClockOffset_v1_t, six 32-bit fields. The P-state and domain are inputs.
const VERSION: i32 = 0x0100_0018;
const P0: i32 = 0;

fn bounds(raw: [i32; 6], domain: i32) -> Option<(i32, i32, i32)> {
    let [VERSION, reported, P0, current, min, max] = raw else {
        return None;
    };
    let (floor, ceiling) = match domain {
        0 => (-400, 250),
        2 => (-1000, 2000),
        _ => return None,
    };
    // Reject invalid data and sentinel values before intersecting the ranges.
    if reported != domain || min < -10_000 || max > 10_000 || !(min..=max).contains(&current) {
        return None;
    }
    Some((current, min.max(floor), max.min(ceiling)))
}

pub fn range(raw: [i32; 6], domain: i32) -> Option<(i32, i32, i32)> {
    // The original value must be restorable through the same setter.
    let (current, lo, hi) = bounds(raw, domain)?;
    (lo..=hi).contains(&current).then_some((current, lo, hi))
}

#[cfg(any(test, not(feature = "rehearsal")))]
#[derive(Clone, Copy)]
enum Action {
    Set,
    Restore,
}

#[cfg(any(test, not(feature = "rehearsal")))]
fn request(raw: [i32; 6], domain: i32, target: i32, action: Action) -> Fallible<[i32; 6]> {
    let (_, lo, hi) = match action {
        Action::Set => range(raw, domain),
        // The driver can round a requested offset beyond Ion's narrower caps.
        // Only the observed value gets this allowance, never the restore target.
        Action::Restore => bounds(raw, domain),
    }
    .ok_or("Invalid P0 clock offset range")?;
    if !(lo..=hi).contains(&target) {
        return Err("P0 clock offset outside permitted range".into());
    }
    Ok([VERSION, domain, P0, target, 0, 0])
}

#[cfg(not(feature = "rehearsal"))]
pub fn set(c: &Card, domain: i32, target: i32) -> Fallible<()> {
    write(c, domain, target, Action::Set)
}

#[cfg(not(feature = "rehearsal"))]
pub fn restore(c: &Card, domain: i32, original: i32) -> Fallible<()> {
    write(c, domain, original, Action::Restore)
}

#[cfg(not(feature = "rehearsal"))]
fn write(c: &Card, domain: i32, target: i32, action: Action) -> Fallible<()> {
    let mut data = request(c.clocks(domain)?, domain, target, action)?;
    // SAFETY: The NVML device belongs to this Card. The v1 buffer is writable
    // and lives for the duration of the synchronous nvmlDeviceSetClockOffsets call.
    unsafe {
        check(
            nvml!(
                c.ml,
                "nvmlDeviceSetClockOffsets",
                unsafe extern "C" fn(usize, *mut i32) -> i32
            )(c.dev, data.as_mut_ptr()),
            "P0 clock offset",
        )?;
    }
    if range(c.clocks(domain)?, domain).map(|r| r.0) != Some(target) {
        return Err("P0 clock offset verification failed".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intersect_driver_and_ion_limits_without_losing_rollback() {
        let core = [VERSION, 0, P0, -200, -500, 150];
        assert_eq!(range(core, 0), Some((-200, -400, 150)));
        assert_eq!(
            request(core, 0, -400, Action::Set).unwrap(),
            [VERSION, 0, P0, -400, 0, 0]
        );
        assert!(request(core, 0, -401, Action::Set).is_err());
        assert!(request(core, 0, 151, Action::Set).is_err());
        let memory = [VERSION, 2, P0, 1250, -500, 3000];
        assert_eq!(range(memory, 2), Some((1250, -500, 2000)));
        assert!(request(memory, 2, 2001, Action::Set).is_err());
        assert!(request(memory, 2, -501, Action::Set).is_err());
        assert_eq!(range([VERSION, 2, P0, 0, 0, 0], 2), Some((0, 0, 0)));
    }

    #[test]
    fn reject_bad_metadata_and_unrestorable_offsets() {
        for raw in [
            [0, 0, P0, 0, -100, 100],
            [VERSION, 2, P0, 0, -100, 100],
            [VERSION, 0, 1, 0, -100, 100],
            [VERSION, 0, P0, 0, 100, -100],
            [VERSION, 0, P0, 101, -100, 100],
            [VERSION, 0, P0, 0, i32::MIN, i32::MAX],
        ] {
            assert!(request(raw, 0, 0, Action::Set).is_err());
            assert!(request(raw, 0, 0, Action::Restore).is_err());
        }
        assert!(range([VERSION, 1, P0, 0, -100, 100], 1).is_none());
    }

    #[test]
    fn only_rollback_can_recover_from_rounding_beyond_ion_limits() {
        for (domain, rounded, original) in [(0, 255, -15), (0, -405, 0), (2, 2001, 500)] {
            let raw = [VERSION, domain, P0, rounded, -1200, 2400];
            assert!(range(raw, domain).is_none());
            assert!(request(raw, domain, original, Action::Set).is_err());
            assert_eq!(
                request(raw, domain, original, Action::Restore).unwrap(),
                [VERSION, domain, P0, original, 0, 0]
            );
            assert!(request(raw, domain, rounded, Action::Restore).is_err());
        }
        let narrow = [VERSION, 0, P0, 255, -100, 300];
        assert!(request(narrow, 0, -150, Action::Restore).is_err());
    }
}
