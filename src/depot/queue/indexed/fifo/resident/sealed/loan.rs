use std::marker::PhantomData;

use crate::{
    base::{Either, num::bounded},
    mem::slot::{Fork, Leaf, Shape},
};

use crate::depot::queue::{
    indexed::fifo::resident::{
        Domain, Pair, Phase, Return, Store,
        sealed::{Entry, ISSUED, Invariant, ORDINAL, SECOND, WORK, pairs, recycle},
    },
    links,
};

struct Key<'p, D: Domain> {
    queue: &'p Store<D>,
    index: links::Index,
    tag: u8,
}

pub struct Select<'p, D: Domain, S>(Key<'p, D>, u8, Invariant<S>);
pub struct Loan<'p, D: Domain, I, O, N = ()>(Key<'p, D>, Invariant<(I, O, N)>);
pub struct Replace<'p, D: Domain, N>(Key<'p, D>, Invariant<N>);

impl<'p, D: Domain> Key<'p, D> {
    fn entry(&self) -> Entry<'p, D> {
        Entry {
            store: &self.queue.slots,
            index: self.index,
        }
    }

    fn retire(&self) -> Phase {
        let entry = self.entry();
        entry.clear::<WORK>();
        let pending = &self.queue.pending;
        pending.set(pending.get() - 1);
        entry.state().phase.replace(Phase::Done)
    }

    fn install<J>(&self, value: J) {
        let place = self.entry().state();
        unsafe { place.value.get().cast::<J>().write(value) };
        place.kind.set(self.tag | ISSUED);
    }
}

impl<'p, D: Domain> Select<'p, D, D::Shape> {
    pub(super) fn new(queue: &'p Store<D>, index: links::Index, tag: u8) -> Self {
        Self(Key { queue, index, tag }, tag & ORDINAL, PhantomData)
    }

    pub fn index<const LAST: u32>(&self) -> bounded::raw::U32<0, LAST> {
        const { assert!(LAST == D::LAST) };
        unsafe { bounded::raw::U32::from_proven(self.0.index.get() as u32) }
    }
}

impl<'p, D: Domain, L: Shape, R> Select<'p, D, Fork<L, R>> {
    pub fn split(self) -> Either<Select<'p, D, L>, Select<'p, D, R>> {
        if self.1 <= L::WIDTH as u8 {
            Either::Left(Select(self.0, self.1, PhantomData))
        } else {
            Either::Right(Select(self.0, self.1 - L::WIDTH as u8, PhantomData))
        }
    }
}

pub trait Direct {}
impl Direct for () {}
impl<J> Direct for Return<J> {}

impl<'p, D: Domain, I, O, N: Direct> Select<'p, D, Leaf<Pair<I, O, N>>> {
    pub fn loan(self) -> Loan<'p, D, I, O, N> {
        Loan(self.0, PhantomData)
    }
}

type Stage<'p, D, I, O, J, R> = Either<Loan<'p, D, I, O, Pair<J, R>>, Loan<'p, D, J, R>>;

impl<'p, D: Domain, I, O, J, R> Select<'p, D, Leaf<Pair<I, O, Pair<J, R>>>> {
    pub fn loan(self) -> Stage<'p, D, I, O, J, R> {
        if self.0.tag & SECOND == 0 {
            Either::Left(Loan(self.0, PhantomData))
        } else {
            Either::Right(Loan(self.0, PhantomData))
        }
    }
}

impl<D: Domain, I, O, N> Loan<'_, D, I, O, N> {
    fn value(&self) -> *mut I {
        self.0.entry().state().value.get().cast()
    }

    pub fn get(&self) -> &I {
        unsafe { &*self.value() }
    }

    pub fn get_mut(&mut self) -> &mut I {
        unsafe { &mut *self.value() }
    }

    pub fn phase(&self) -> Phase {
        self.0.entry().state().phase.get()
    }

    pub fn retry(self) {
        let entry = self.0.entry();
        entry.state().kind.set(self.0.tag);
        entry.push_if_idle::<WORK>();
    }

    pub fn complete(self, result: O) -> Option<Option<D::Meta>> {
        if self.0.retire() == Phase::Detached {
            let input = unsafe { self.value().read() };
            recycle(&self.0.entry());
            drop(input);
            None
        } else {
            let pair = self.value().cast::<pairs::Fields<I, O>>();
            unsafe { (&raw mut (*pair).output).write(result) };
            Some(self.0.entry().state().meta.get())
        }
    }
}

impl<'p, D: Domain, I, O, N: pairs::Tail> Loan<'p, D, I, O, N> {
    pub fn advance(self) -> (I, Replace<'p, D, N>) {
        let mut key = self.0;
        let place = key.entry().state();
        place.kind.set(0);
        key.tag |= SECOND;
        let value = unsafe { place.value.get().cast::<I>().read() };
        (value, Replace(key, PhantomData))
    }
}

impl<'p, D: Domain, J, R> Replace<'p, D, Pair<J, R>> {
    pub fn insert(self, value: J) -> Loan<'p, D, J, R> {
        self.0.install(value);
        Loan(self.0, PhantomData)
    }
}

impl<D: Domain, J> Replace<'_, D, Return<J>> {
    pub fn complete(self, result: J) -> Option<Option<D::Meta>> {
        if self.0.retire() == Phase::Detached {
            recycle(&self.0.entry());
            None
        } else {
            self.0.install(result);
            Some(self.0.entry().state().meta.get())
        }
    }
}
