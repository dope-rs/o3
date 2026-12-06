use std::num::NonZero;

use crate::depot::{
    arena::slab::key::{Generation, Handle},
    index::Stored,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C, align(8))]
pub struct Parts<const MAX: u32 = { u32::MAX }, I = u32> {
    pub(in crate::depot::arena::slab::key) index: I,
    pub(in crate::depot::arena::slab::key) epoch: Generation<MAX>,
}

impl<const MAX: u32> Parts<MAX> {
    pub const fn new(index: u32, epoch: Generation<MAX>) -> Self {
        Self { index, epoch }
    }

    #[must_use]
    pub const fn from_raw(raw: NonZero<u64>) -> Option<Self> {
        let _ = Generation::<MAX>::MIN;
        match NonZero::new((raw.get() >> 32) as u32) {
            Some(epoch) if epoch.get() <= MAX => {
                Some(Self::new(raw.get() as u32, Generation(epoch)))
            }
            _ => None,
        }
    }

    pub(in crate::depot) fn from_stored<Tag>(stored: Stored<Handle<Tag, MAX>>) -> Self {
        let raw = stored.into_raw();
        // SAFETY: Stored retains a word emitted from this exact bounded, nonzero generation.
        let epoch = unsafe { NonZero::new_unchecked((raw >> 32) as u32) };
        Self::new(raw as u32, Generation(epoch))
    }

    pub const fn into_raw(self) -> NonZero<u64> {
        let raw = (self.epoch.get() as u64) << 32 | self.index as u64;
        // SAFETY: the high half is the retained nonzero generation.
        unsafe { NonZero::new_unchecked(raw) }
    }

    /// Widens the generation domain while retaining the packed identity.
    pub const fn widen<const TO: u32>(self) -> Parts<TO> {
        const { assert!(MAX <= TO, "bounds") };
        Parts::new(self.index, Generation(self.epoch.nonzero()))
    }

    pub const fn index(self) -> u32 {
        self.index
    }

    pub const fn generation(self) -> Generation<MAX> {
        self.epoch
    }
}
