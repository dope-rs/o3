use std::{marker, num::NonZero};

use crate::{
    base::num::bounded,
    depot::{
        self,
        index::Stored,
        map::keyed::exact::{self, Index as _},
        queue::links,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(C)]
pub struct Packed<I, D> {
    tag: NonZero<u32>,
    position: bounded::raw::U32<0, { u32::MAX - 1 }>,
    domain: marker::PhantomData<*mut (I, D)>,
}

impl<I: Copy + Eq, D: Copy + Eq> Packed<I, D> {
    pub const fn new(
        _: D,
        tag: NonZero<u32>,
        position: bounded::raw::U32<0, { u32::MAX - 1 }>,
    ) -> Self {
        Self {
            tag,
            position,
            domain: marker::PhantomData,
        }
    }

    pub const fn position(self) -> bounded::raw::U32<0, { u32::MAX - 1 }> {
        self.position
    }

    pub fn identity(self) -> u64 {
        self.word().get()
    }

    pub fn id(self) -> I
    where
        I: From<NonZero<u32>>,
    {
        I::from(self.tag)
    }
}

impl<I, D> From<Packed<I, D>> for NonZero<u32> {
    fn from(key: Packed<I, D>) -> Self {
        key.tag
    }
}

impl<I, D> From<Packed<I, D>> for links::Index {
    fn from(key: Packed<I, D>) -> Self {
        key.position.into()
    }
}

unsafe impl<I: Copy + Eq, D: Copy + Eq> depot::raw::Key for Packed<I, D> {
    type Raw = u64;
    const VACANT: u64 = 0;

    fn index(self) -> usize {
        self.position.into_usize()
    }

    fn into_raw(self) -> u64 {
        self.identity()
    }

    fn from_raw(stored: Stored<Self>) -> Self {
        let word = stored.into_raw();
        Self {
            tag: unsafe { NonZero::new_unchecked((word >> 32) as u32) },
            position: unsafe { bounded::raw::U32::from_proven(word as u32) },
            domain: marker::PhantomData,
        }
    }
}

impl<I: Copy + Eq, D: Copy + Eq> exact::Index for Packed<I, D> {
    fn index(self) -> usize {
        depot::raw::Key::index(self)
    }

    fn word(self) -> NonZero<u64> {
        const WORD: NonZero<u64> = NonZero::<u64>::MIN.saturating_add(u32::MAX as u64);
        NonZero::<u64>::from(self.tag).saturating_mul(WORD) | u64::from(self.position.get())
    }

    fn key(stored: exact::Stored<Self>) -> Self {
        depot::raw::Key::from_raw(stored.into())
    }
}

const _: () = {
    assert!(size_of::<Packed<(), ()>>() == size_of::<u64>());
    assert!(size_of::<Option<Packed<(), ()>>>() == size_of::<u64>());
    assert!(align_of::<Packed<(), ()>>() == align_of::<u32>());
};
