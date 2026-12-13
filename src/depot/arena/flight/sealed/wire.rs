use std::{marker::PhantomData, num::NonZero};

#[derive(Clone, Copy, Debug)]
#[repr(transparent)]
pub struct Wire<T: Copy, const I: u32, const G: u32> {
    raw: NonZero<u64>,
    value: PhantomData<*mut T>,
}

impl<T: Copy, const I: u32, const G: u32> Wire<T, I, G> {
    pub(super) const VALID: bool = I != 0 && I <= u32::BITS && G != 0 && G <= u32::BITS;
    pub(super) const MASK: u32 = !u32::MAX.unbounded_shl(I);
    pub(super) const LIMIT: usize = if Self::VALID {
        (Self::MASK as usize).saturating_add(1)
    } else {
        0
    };
    const STEP: NonZero<u64> = NonZero::<u64>::MIN.saturating_add(Self::MASK as u64);
    const GENERATION: u64 = (!u64::MAX.unbounded_shl(G)).unbounded_shl(I);

    pub(super) fn first(index: u32) -> Self {
        Self {
            raw: Self::STEP | u64::from(index),
            value: PhantomData,
        }
    }

    pub fn from_exposed(raw: u64) -> Option<Self> {
        if !Self::VALID || raw > (Self::GENERATION | u64::from(Self::MASK)) {
            return None;
        }
        Self::admit(raw)
    }

    fn admit(raw: u64) -> Option<Self> {
        Some(Self {
            raw: NonZero::new(raw & Self::GENERATION)? | raw,
            value: PhantomData,
        })
    }

    pub const fn expose(self) -> u64 {
        self.raw.get()
    }

    pub(super) const fn index(self) -> u32 {
        self.expose() as u32 & Self::MASK
    }

    pub(super) fn next(self) -> Option<Self> {
        Self::admit(self.expose().wrapping_add(Self::STEP.get()))
    }
}

impl<T: Copy, const I: u32, const G: u32> PartialEq for Wire<T, I, G> {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl<T: Copy, const I: u32, const G: u32> Eq for Wire<T, I, G> {}
