use crate::buffer::storage::provided;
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
