use std::marker;

use crate::depot::{
    self,
    arena::linked::{
        self,
        fifo::{self, ends},
    },
    capacity, index,
    queue::{
        indexed::keyed,
        links,
        round::{self, phase},
    },
};
use crate::{alloc::tail, mem};

mod values;

/// Retained ownership carrying exactly the predicate named by P.
#[repr(transparent)]
pub struct Proof<S, P: depot::Predicate> {
    value: S,
    invariant: marker::PhantomData<fn(*mut S, *mut P)>,
}

const fn pack<S, P: depot::Predicate>(value: S) -> Proof<S, P> {
    Proof {
        value,
        invariant: marker::PhantomData,
    }
}

impl<O, I: Copy + Eq, const FRONT: bool> Proof<(O, I, Option<I>), fifo::Insert<FRONT>> {
    /// # Safety
    /// Retain the exact prior ends and a detached item in their store, linked to the old head if FRONT or terminated otherwise.
    pub const unsafe fn insert(ends: O, item: I, previous: Option<I>) -> Self {
        pack((ends, item, previous))
    }
}

type Joined<'a, L> = (
    &'a ends::Cell<L>,
    L,
    L,
    Option<<L as depot::raw::Link>::Item>,
);

impl<'a, L: depot::raw::Link> Proof<Joined<'a, L>, fifo::Join> {
    /// # Safety
    /// Retain disjoint stable chains in one store through publication with the prior tail linked to the nonempty source.
    pub const unsafe fn join(
        ends: &'a ends::Cell<L>,
        head: L,
        tail: L,
        previous: Option<L::Item>,
    ) -> Self {
        pack((ends, head, tail, previous))
    }
}

impl<'a, L: depot::raw::Link> Proof<(ends::Front<'a, L>, L), fifo::Detach> {
    /// # Safety
    /// Retain this exact front and its stored successor unchanged until consumption.
    pub const unsafe fn detach(front: ends::Front<'a, L>, next: L) -> Self {
        pack((front, next))
    }
}

impl<S, P: depot::Predicate> Proof<S, P> {
    pub fn into_inner(self) -> S {
        self.value
    }
}

impl<S, P> Proof<S, index::Initialized<P>> {
    /// # Safety
    /// The owner and plane satisfy P, initialization, lifetimes, pinning and aliasing through the last derived use.
    /// For projection, the key must name an initialized slot within this exact source and plane.
    pub const unsafe fn initialized(value: S) -> Self {
        pack(value)
    }
}

impl<'a, 'd, H: 'd, T: 'd, R: mem::Return<Item = tail::raw::Portion<'d, H, T>>>
    Proof<(&'a mem::Lease<R>, usize), index::Initialized<()>>
{
    pub fn portion(self) -> (&'a mem::Lease<R>, &'d T) {
        let (owner, index) = self.value;
        (owner, unsafe {
            owner.item().as_slice().get_unchecked(index)
        })
    }
}

impl<S, K> Proof<(S, K), capacity::Physical> {
    /// # Safety
    /// The key is in this source's physical domain throughout the operation.
    pub const unsafe fn physical(source: S, key: K) -> Self {
        pack((source, key))
    }
}

impl<S, K, P> Proof<(S, K), index::Vacant<P>> {
    /// # Safety
    /// The source exclusively retains this admissible vacant position in P until publication.
    pub const unsafe fn vacant(source: S, key: K) -> Self {
        pack((source, key))
    }
}

impl<S, P> Proof<(S, links::Index), index::Unborrowed<P>> {
    /// # Safety
    /// The live initialized row in P has no outstanding or competing borrower.
    pub const unsafe fn unborrowed(source: S, key: links::Index) -> Self {
        pack((source, key))
    }
}

impl<'a, R> Proof<&'a mut R, linked::Available> {
    /// # Safety
    /// This exclusive reserve retains one unspent credit for the consuming operation.
    pub const unsafe fn available(reserve: &'a mut R) -> Self {
        pack(reserve)
    }
}

impl<S, D> Proof<(S, D), linked::Same> {
    /// # Safety
    /// Retain one store, partition, accounting policy, reciprocal state and sole return authority through consumption.
    pub const unsafe fn same(source: S, slot: D) -> Self {
        pack((source, slot))
    }
}

impl<S, D> Proof<(S, D), fifo::Insert<false>> {
    /// # Safety
    /// Transfer the sole drop right on a detached, terminated singleton to stable exclusive ends in the same store.
    pub const unsafe fn append(source: S, dest: D) -> Self {
        pack((source, dest))
    }
}

impl<O, const LINKED: bool> Proof<O, keyed::Membership<LINKED>> {
    /// # Safety
    /// Retain the selected key, hook and FIFO with this membership on every plane selectable through the owner.
    pub const unsafe fn membership(owner: O) -> Self {
        pack(owner)
    }
}

impl<'a, H: depot::raw::Hooks + ?Sized, L: depot::raw::Hooks + ?Sized, P: Copy>
    Proof<(round::Join<'a, H, L>, links::Index), phase::Ready<P>>
where
    phase::Ready<P>: depot::Predicate,
{
    /// # Safety
    /// Retain reciprocal stores and disjoint heads. The index must satisfy P in this FIFO
    /// through consumption (exclusive vacancy, linked membership or the current front).
    pub const unsafe fn round(join: round::Join<'a, H, L>, index: links::Index, _: P) -> Self {
        pack((join, index))
    }
}

impl<S, K, P> Proof<(S, K), index::Initialized<P>> {
    pub const fn source(&self) -> &S {
        &self.value.0
    }
    pub const fn key(&self) -> &K {
        &self.value.1
    }
}

const _: () = {
    assert!(
        std::mem::size_of::<Proof<(&'static (), usize), index::Initialized<()>>>()
            == 2 * std::mem::size_of::<usize>()
    );
    assert!(
        std::mem::size_of::<Option<Proof<(&'static (), usize), index::Initialized<()>>>>()
            == 2 * std::mem::size_of::<usize>()
    );
};
