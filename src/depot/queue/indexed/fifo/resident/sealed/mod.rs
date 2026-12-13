use crate::{
    alloc,
    depot::queue::indexed::fifo::{
        self,
        resident::{Domain, Phase, sealed::pairs::Routes},
    },
};
use std::{
    cell::{Cell, UnsafeCell},
    marker::PhantomData,
    mem::MaybeUninit,
};

pub(super) mod loan;
pub(super) mod pairs;
pub(super) mod slots;

const FREE: usize = 0;
const WORK: usize = 1;
const ORDINAL: u8 = 63;
const SECOND: u8 = 64;
const ISSUED: u8 = 128;

struct Place<D: Domain> {
    value: UnsafeCell<MaybeUninit<D::Shape>>,
    aux: UnsafeCell<MaybeUninit<D::Space>>,
    meta: Cell<Option<D::Meta>>,
    kind: Cell<u8>,
    phase: Cell<Phase>,
}

impl<D: Domain> alloc::Blank for Place<D> {
    const BLANK: Self = Self {
        value: UnsafeCell::new(MaybeUninit::uninit()),
        aux: UnsafeCell::new(MaybeUninit::uninit()),
        meta: Cell::new(None),
        kind: Cell::new(0),
        phase: Cell::new(Phase::Done),
    };
}

impl<D: Domain> Drop for Place<D> {
    fn drop(&mut self) {
        let end = pairs::End::new(self);
        let ordinal = (end.tag & ORDINAL) as usize;
        if ordinal != 0 {
            D::Shape::release(end, ordinal, self.phase.get() == Phase::Done);
        }
    }
}

type Invariant<T> = PhantomData<fn(T) -> T>;
type Entry<'p, D> = fifo::raw::Entry<'p, (), Place<D>, 2, ()>;

fn recycle<D: Domain>(entry: &Entry<'_, D>) {
    entry.state().kind.set(0);
    unsafe { entry.write_back::<FREE, false>(()) };
}
