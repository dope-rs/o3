use crate::buffer::storage::provided::{self, native};
use std::iter;

pub struct Key;

pub trait Batch: Sized {
    type Roots<'d>
    where
        Self: 'd;

    fn activate(&mut self, _: Key) -> (Self::Roots<'_>, impl Iterator<Item = ()> + '_);
}

impl Batch for () {
    type Roots<'d> = ();

    fn activate(&mut self, _: Key) -> ((), impl Iterator<Item = ()> + '_) {
        ((), iter::empty())
    }
}

impl<A: Batch> Batch for &mut A {
    type Roots<'d>
        = A::Roots<'d>
    where
        Self: 'd;

    fn activate(&mut self, key: Key) -> (Self::Roots<'_>, impl Iterator<Item = ()> + '_) {
        A::activate(self, key)
    }
}

impl<T, C> Batch for provided::raw::Arena<T, C> {
    type Roots<'d>
        = provided::raw::Root<'d, T, C>
    where
        Self: 'd;

    fn activate(&mut self, _: Key) -> (Self::Roots<'_>, impl Iterator<Item = ()> + '_) {
        let (root, terminal) = unsafe { self.enter_scope() };
        (root, terminal.map(drop))
    }
}

impl<C: native::raw::Context> Batch for (&mut provided::raw::Arena<(), C, native::raw::Ring>, u32) {
    type Roots<'d>
        = provided::raw::Root<'d, (), C, native::raw::Ring>
    where
        Self: 'd;

    fn activate(&mut self, _: Key) -> (Self::Roots<'_>, impl Iterator<Item = ()> + '_) {
        let root = unsafe { self.0.enter(self.1) };
        let slots = root.view.as_slice();
        (
            root,
            slots.iter().map(|slot| unsafe { slot.entry.refund_live() }),
        )
    }
}

impl<A: Batch, B: Batch> Batch for (A, B) {
    type Roots<'d>
        = (A::Roots<'d>, B::Roots<'d>)
    where
        Self: 'd;

    fn activate(&mut self, _: Key) -> (Self::Roots<'_>, impl Iterator<Item = ()> + '_) {
        let (left, first) = self.0.activate(Key);
        let (right, last) = self.1.activate(Key);
        ((left, right), last.chain(first))
    }
}
