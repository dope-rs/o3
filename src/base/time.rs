//! Serializable civil-time values without ambient clock authority.

use std::{borrow, marker, num::NonZero, time};

use crate::base::Zero;

pub enum Amount<const N: u64> {}

impl<const N: u64> Amount<N> {
    const POSITIVE: NonZero<u64> = {
        assert!(N != 0);
        NonZero::<u64>::MIN.saturating_add(N - 1)
    };

    pub fn average(current: time::Duration, sample: time::Duration) -> time::Duration {
        const { assert!(matches!(N, 2 | 4 | 8)) };
        let count = Self::POSITIVE;
        let weight = count.get() - 1;
        let secs = weight * (current.as_secs() / count) + sample.as_secs() / count;
        let nanos = (weight * (current.as_secs() % count) + sample.as_secs() % count)
            * (1_000_000_000 / count)
            + (weight * u64::from(current.subsec_nanos()) + u64::from(sample.subsec_nanos()))
                / count;
        time::Duration::new(secs + nanos / 1_000_000_000, (nanos % 1_000_000_000) as u32)
    }
}

pub(crate) fn saturating_add(now: time::Instant, span: time::Duration) -> time::Instant {
    match now.checked_add(span) {
        Some(due) => due,
        None => furthest(now, span),
    }
}

#[cold]
fn furthest(now: time::Instant, mut upper: time::Duration) -> time::Instant {
    let mut lower = time::Duration::ZERO;
    let mut at = now;
    loop {
        let middle = Amount::<2>::average(lower, upper);
        if middle == lower {
            return at;
        }
        match now.checked_add(middle) {
            Some(due) => {
                lower = middle;
                at = due;
            }
            None => upper = middle,
        }
    }
}

/// A representation-preserving proof that a duration is non-zero.
/// APIs can retain it instead of rechecking the duration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct Positive(time::Duration);

impl Positive {
    pub const fn from_secs<const N: u64>() -> Self {
        Self(time::Duration::from_secs(Amount::<N>::POSITIVE.get()))
    }

    pub const fn from_millis<const N: u64>() -> Self {
        Self(time::Duration::from_millis(Amount::<N>::POSITIVE.get()))
    }

    pub const fn try_new(duration: time::Duration) -> Result<Self, Zero> {
        if duration.is_zero() {
            Err(Zero)
        } else {
            Ok(Self(duration))
        }
    }

    pub const fn get(self) -> time::Duration {
        self.0
    }
}

impl borrow::Borrow<time::Duration> for Positive {
    fn borrow(&self) -> &time::Duration {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Nanos;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Seconds;

/// Unit-branded ticks elapsed since the Unix epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct Unix<U>(u64, marker::PhantomData<fn(U) -> U>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offset {
    pub at: Unix<Nanos>,
    pub duration: time::Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shift {
    Scale(Offset),
    Range(Offset),
}

impl<U> Unix<U> {
    pub const ZERO: Self = Self::new(0);

    pub const fn new(ticks: u64) -> Self {
        Self(ticks, marker::PhantomData)
    }

    pub const fn ticks(&self) -> u64 {
        self.0
    }
}

impl Unix<Nanos> {
    fn scale(self, duration: time::Duration) -> Result<(u64, Offset), Shift> {
        let offset = Offset { at: self, duration };
        let ticks = u64::try_from(duration.as_nanos()).map_err(|_range| Shift::Scale(offset))?;
        Ok((ticks, offset))
    }

    pub fn try_add(self, duration: time::Duration) -> Result<Self, Shift> {
        let (ticks, offset) = self.scale(duration)?;
        let at = self.0.checked_add(ticks).ok_or(Shift::Range(offset))?;
        Ok(Self::new(at))
    }

    pub fn try_sub(self, duration: time::Duration) -> Result<Self, Shift> {
        let (ticks, offset) = self.scale(duration)?;
        let at = self.0.checked_sub(ticks).ok_or(Shift::Range(offset))?;
        Ok(Self::new(at))
    }

    pub const fn floor_secs(self) -> Unix<Seconds> {
        Unix::new(self.0 / 1_000_000_000)
    }
}

const _: () = {
    assert!(std::mem::size_of::<Positive>() == std::mem::size_of::<time::Duration>());
    assert!(std::mem::align_of::<Positive>() == std::mem::align_of::<time::Duration>());
    assert!(!std::mem::needs_drop::<Positive>());
};
const _: () = {
    assert!(std::mem::size_of::<Unix<Nanos>>() == std::mem::size_of::<u64>());
    assert!(std::mem::align_of::<Unix<Nanos>>() == std::mem::align_of::<u64>());
    assert!(!std::mem::needs_drop::<Unix<Nanos>>());
};
const _: () = {
    assert!(
        std::mem::size_of::<Shift>() <= std::mem::size_of::<(Unix<Nanos>, time::Duration, u64)>()
    );
    assert!(
        std::mem::align_of::<Shift>() <= std::mem::align_of::<(Unix<Nanos>, time::Duration, u64)>()
    );
    assert!(!std::mem::needs_drop::<Shift>());
};
