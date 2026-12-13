use std::{borrow::Borrow, num};

use crate::buffer::{
    pool::owners::Measured,
    write::consume::{self, Consume as _},
};

/// One nonzero window capacity bounded by its owning window's ceiling.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::buffer) struct Capacity<const MAX: usize>(num::NonZero<u32>);

impl<const MAX: usize> Capacity<MAX> {
    const VALID: () = assert!(
        MAX <= u32::MAX as usize,
        "window capacity ceiling must fit u32"
    );

    pub(in crate::buffer) fn try_new(value: num::NonZero<usize>) -> Result<Self, consume::Error> {
        let () = Self::VALID;
        if let Ok(count) = num::NonZero::<u32>::try_from(value)
            && count.get() <= MAX as u32
        {
            Ok(Self(count))
        } else {
            Err(consume::Error::new(value, MAX))
        }
    }

    pub(in crate::buffer) fn try_append(
        snapshot: &super::Snapshot<MAX>,
        added: usize,
    ) -> Result<Option<Self>, consume::Error> {
        let () = Self::VALID;
        let used = snapshot.remaining();
        consume::Error::check(added, MAX - used)?;
        Ok(Self::appended(used, added))
    }

    pub(in crate::buffer) fn try_slices<'a, I, const N: usize>(
        snapshot: &super::Snapshot<MAX>,
        slices: I,
    ) -> Result<(Measured<I>, Option<Self>), consume::Error>
    where
        I: Borrow<[&'a [u8]; N]>,
    {
        let () = Self::VALID;
        let used = snapshot.remaining();
        let src = Measured::try_slices(slices, MAX - used)?;
        let required = Self::appended(used, src.len());
        Ok((src, required))
    }

    fn appended(used: usize, added: usize) -> Option<Self> {
        num::NonZero::new(added as u32).map(|added| Self(added.saturating_add(used as u32)))
    }

    pub(in crate::buffer) const fn get(self) -> u32 {
        self.0.get()
    }

    pub(in crate::buffer) const fn nonzero(self) -> num::NonZero<u32> {
        self.0
    }

    pub(in crate::buffer) fn grow(self, required: Self) -> Self {
        let mut target = self.0;
        while target < required.0 {
            target = target.saturating_add(target.get());
        }
        if let Some(ceiling) = const { num::NonZero::new(MAX as u32) } {
            target = target.min(ceiling);
        }
        Self(target)
    }

    /// Doubles this capacity within the owner's admitted ceiling.
    /// Both current and required capacities belong to that unchanged ceiling.
    pub(in crate::buffer) fn grow_to(self, required: Self, ceiling: Self) -> Self {
        Self(self.grow(required).0.min(ceiling.0))
    }
}

impl From<num::NonZero<u32>> for Capacity<{ u32::MAX as usize }> {
    fn from(value: num::NonZero<u32>) -> Self {
        Self(value)
    }
}

const _: () = {
    assert!(size_of::<Capacity<1>>() == size_of::<u32>());
    assert!(size_of::<Option<Capacity<1>>>() == size_of::<u32>());
};
