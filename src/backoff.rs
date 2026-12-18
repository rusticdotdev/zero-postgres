use std::time::Duration;

use crate::error::Error;

const BASE: Duration = Duration::from_millis(50);
const CAP: Duration = Duration::from_secs(2);

pub(crate) fn full_jitter(attempt: u32) -> Duration {
    use std::hash::{BuildHasher, RandomState};
    let window = BASE.saturating_mul(1 << attempt.min(31)).min(CAP);
    let random = RandomState::new().hash_one(attempt);
    window.mul_f64(random as f64 / u64::MAX as f64)
}

pub(crate) fn is_permanent(error: &Error) -> bool {
    matches!(
        error,
        Error::InvalidOpts(_) | Error::InvalidUsage(_) | Error::Unsupported(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_jitter_stays_within_window() {
        for attempt in 0..64 {
            let window = BASE.saturating_mul(1 << attempt.min(31)).min(CAP);
            for _ in 0..100 {
                let sleep = full_jitter(attempt);
                assert!(sleep <= window, "attempt {attempt}: {sleep:?} > {window:?}");
                assert!(sleep <= CAP, "attempt {attempt}: {sleep:?} > {CAP:?}");
            }
        }
        for attempt in [32, 100, u32::MAX] {
            assert!(full_jitter(attempt) <= CAP);
        }
    }

    #[test]
    fn only_option_errors_are_permanent() {
        assert!(is_permanent(&Error::InvalidOpts(String::new())));
        assert!(is_permanent(&Error::InvalidUsage(String::new())));
        assert!(is_permanent(&Error::Unsupported(String::new())));
        assert!(!is_permanent(&Error::Network(
            std::io::ErrorKind::ConnectionRefused.into()
        )));
        assert!(!is_permanent(&Error::ConnectionBroken));
    }
}
