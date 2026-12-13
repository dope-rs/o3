use std::{cell::Cell, marker, rc::Weak};

use crate::common::alloc::system::Tracker;
use o3::{
    alloc,
    depot::{arena::pool::recycle, capacity::Count},
    mem,
};

pub struct Cold<T>(pub recycle::Store<T>, usize);

impl<T: Default> Cold<T> {
    pub fn try_new() -> Result<Self, alloc::Error> {
        let (store, counts) = Tracker::measure(|| recycle::Store::try_new(Count::new(2)));
        assert_eq!(counts, [1, counts[1], 0, 0]);
        Ok(Self(store?, counts[1]))
    }

    pub fn release(self) {
        let release = Tracker::begin();
        drop(self.0);
        release.assert_freed(1, self.1);
    }
}

#[derive(Default)]
pub struct Pinned {
    pub value: Cell<usize>,
    pub pin: marker::PhantomPinned,
}

pub struct Occupant<'a> {
    pub pool: Weak<recycle::Store<mem::raw::Storage<Self, u8>>>,
    pub value: u8,
    pub drops: &'a Cell<Option<usize>>,
}

impl Drop for Occupant<'_> {
    fn drop(&mut self) {
        assert!(matches!(self.pool.upgrade(), Some(pool) if pool.take().is_none()));
        crate::common::bump(self.drops);
    }
}
