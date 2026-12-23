use crate::proof::outcome;
use std::{num, time};

/// a time that is not zero
#[derive(Debug, Clone, Copy, Eq, PartialEq, PartialOrd, Ord)]
pub struct Tenure {
    time: time::Duration,
}

impl Tenure {
    pub const fn try_new(time: time::Duration) -> Result<Self, outcome::Dry> {
        if time.is_zero() {
            Err(outcome::Dry)
        } else {
            Ok(Self { time })
        }
    }

    /// in milliseconds, rounded up
    pub const fn ceil(self) -> Result<num::NonZeroU64, time::Duration> {
        let millis = self.time.as_secs() as u128 * 1000
            + self.time.subsec_nanos().div_ceil(1_000_000) as u128;
        match num::NonZeroU64::new(millis as u64) {
            Some(value) if millis <= u64::MAX as u128 => Ok(value),
            _ => Err(self.time),
        }
    }
}

impl From<Tenure> for time::Duration {
    fn from(value: Tenure) -> Self {
        value.time
    }
}

const _: () = assert!(size_of::<Tenure>() == size_of::<time::Duration>());
