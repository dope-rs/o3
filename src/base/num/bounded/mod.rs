use std::num::NonZero;

pub mod raw;
pub(crate) mod sealed;

const fn nonzero(min: usize, max: usize) {
    assert!(
        1 <= min && min <= max,
        "nonzero bound requires 1 <= MIN <= MAX"
    );
}

const fn contains(value: usize, min: usize, max: usize) -> bool {
    min <= value && value <= max
}

const fn prefix(value: usize, limit: usize) -> usize {
    if value > limit { limit } else { value }
}

const fn clamp(value: usize, min: usize, max: usize) -> usize {
    if value < min { min } else { prefix(value, max) }
}

/// An extent beyond the inclusive `0..=MAX` range.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Overflow<const MAX: u32> {
    excess: NonZero<usize>,
}

impl<const MAX: u32> Overflow<MAX> {
    /// `excess` is the difference between an admitted `usize` and `MAX`.
    pub(crate) const fn new(excess: NonZero<usize>) -> Self {
        Self { excess }
    }

    pub const fn actual(self) -> usize {
        MAX as usize + self.excess.get()
    }
}

/// A `u64` proven to lie in the inclusive `MIN..=MAX` range.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct U64<const MIN: u64, const MAX: u64>(u64);

impl<const MIN: u64, const MAX: u64> U64<MIN, MAX> {
    pub const fn new(value: u64) -> Option<Self> {
        Self::from_usize(value as usize)
    }

    pub const fn from_usize(value: usize) -> Option<Self> {
        if contains(value, MIN as usize, MAX as usize) {
            Some(Self(value as u64))
        } else {
            None
        }
    }

    /// Clamps to the inclusive bounds.
    pub const fn clamp(value: u64) -> Self {
        const { assert!(MIN <= MAX, "bounded U64 clamp requires MIN <= MAX") };
        Self(clamp(value as usize, MIN as usize, MAX as usize) as u64)
    }

    pub const fn get(self) -> u64 {
        self.0
    }

    pub const fn widen<const LOW: u64, const HIGH: u64>(self) -> U64<LOW, HIGH> {
        const { assert!(LOW <= MIN && MAX <= HIGH, "widen") };
        U64(self.0)
    }
}

impl<const MAX: u64> U64<0, MAX> {
    /// Subtracts while retaining this value's admitted upper bound.
    pub const fn checked_sub(self, value: u64) -> Option<Self> {
        match self.0.checked_sub(value) {
            Some(value) => Some(Self(value)),
            None => None,
        }
    }

    /// Extracts the bits selected by `MAX`, retaining their numeric upper bound.
    pub const fn mask(value: u64) -> Self {
        Self(value & MAX)
    }
}

/// A count in `0..=MAX`, retained through checked additions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Usize<const MAX: usize>(usize);

/// A nonzero `usize` retained within the inclusive `MIN..=MAX` bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct NonZeroUsize<const MIN: usize, const MAX: usize>(NonZero<usize>);

impl<const MIN: usize, const MAX: usize> NonZeroUsize<MIN, MAX> {
    const RANGE: () = nonzero(MIN, MAX);

    pub const fn new(value: usize) -> Option<Self> {
        let () = Self::RANGE;
        match NonZero::new(value) {
            Some(n) if contains(value, MIN, MAX) => Some(Self(n)),
            _ => None,
        }
    }

    pub const fn get(self) -> usize {
        self.0.get()
    }

    /// Retains the admitted count without checking its upper bound again.
    pub const fn into_count(self) -> Usize<MAX> {
        Usize(self.get())
    }
}

/// The exact addition that exceeded its remaining bounded range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error {
    pub value: usize,
    pub incoming: NonZero<usize>,
    pub maximum: usize,
}

impl<const MAX: usize> Usize<MAX> {
    pub const ZERO: Self = Self(0);
    pub const MAX: Self = Self(MAX);

    pub const fn new(value: usize) -> Option<Self> {
        if value <= MAX {
            Some(Self(value))
        } else {
            None
        }
    }

    pub const fn prefix(value: usize, limit: Self) -> Self {
        Self(prefix(value, limit.0))
    }

    pub const fn get(self) -> usize {
        self.0
    }

    pub const fn try_add(self, incoming: usize) -> Result<Self, Error> {
        if incoming > MAX - self.0 {
            return Err(Error {
                value: self.0,
                incoming: NonZero::<usize>::MIN.saturating_add(incoming - 1),
                maximum: MAX,
            });
        }
        Ok(Self(self.0 + incoming))
    }

    /// Narrows a proved range without validating its value again.
    pub const fn into_u32<const END: u32>(self) -> raw::U32<0, END> {
        const { assert!(MAX <= END as usize) };
        raw::U32(self.0 as u32)
    }
}

const _: () = {
    assert!(size_of::<raw::NonZeroU32<1, 16>>() == size_of::<u32>());
    assert!(size_of::<Option<raw::NonZeroU32<1, 16>>>() == size_of::<u32>());
    assert!(size_of::<NonZeroUsize<1, 16>>() == size_of::<usize>());
    assert!(size_of::<Option<NonZeroUsize<1, 16>>>() == size_of::<usize>());
    assert!(size_of::<Overflow<{ i32::MAX as u32 }>>() == size_of::<usize>());
    assert!(size_of::<Usize<16_384>>() == size_of::<usize>());
    assert!(size_of::<Error>() == 3 * size_of::<usize>());
    assert!(size_of::<Option<Error>>() == size_of::<Error>());
};
