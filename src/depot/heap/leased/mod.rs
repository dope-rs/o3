use std::num::NonZero;

use crate::base::{marker::ThreadBound, num::bounded};

mod sealed;
pub use sealed::storage::Storage;

const FREE: u32 = u32::MAX;
const IDLE: u32 = FREE - 1;
const FIRED: u32 = FREE - 2;

type Slot = bounded::raw::U32<0, { u32::MAX - 1 }>;

#[repr(transparent)]
pub(crate) struct Key(NonZero<u32>, ThreadBound);

pub(crate) struct Selected<'a, P: Ord, R> {
    core: &'a mut Storage<P, R>,
    slot: Slot,
    phase: u32,
}

pub(crate) struct Minimum<'a, P: Ord, R>(&'a mut Storage<P, R>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State<T> {
    Idle,
    Armed(T),
    Fired,
}

impl<'a, P: Ord, R> Selected<'a, P, R> {
    pub(crate) fn state(&self) -> State<&P> {
        match self.phase {
            IDLE => State::Idle,
            FIRED => State::Fired,
            position => State::Armed(self.core.priority_at(position)),
        }
    }

    pub(crate) fn resident(&self) -> &R {
        self.core.resident(self.slot)
    }

    pub(crate) fn set<const REPLACE: bool>(self, priority: P) -> &'a R {
        self.core.set::<REPLACE>(self.slot, self.phase, priority);
        self.core.resident(self.slot)
    }

    pub(crate) fn clear(self) -> (Option<P>, &'a R) {
        let old = self.core.clear(self.slot, self.phase);
        (old, self.core.resident(self.slot))
    }
}

impl<'a, P: Ord, R> Minimum<'a, P, R> {
    pub(crate) fn priority(&self) -> &P {
        self.0.priority_at(0)
    }

    pub(crate) fn fire(self) -> &'a R {
        self.0.fire()
    }
}

const _: () = {
    assert!(size_of::<Option<Key>>() == size_of::<u32>());
    assert!(size_of::<Storage<u128, u64>>() == 6 * size_of::<usize>());
};
