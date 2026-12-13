//! Shared storage proofs and operations that consume their exact owning capabilities.

use std::{
    cell::Cell, marker, marker::PhantomData, mem, mem::MaybeUninit, num::NonZero, ops, pin::Pin,
    ptr,
};

use crate::{
    alloc::{self, array},
    base::cell::region,
};

pub use proof::Proof;
pub(in crate::depot) use proof::{ChainCount, Numeric, Sealed};

/// # Safety
/// The output retains the source's ownership, lifetime, exact slot, state, and plane.
/// Borrowed outputs cannot create ownership or exclusivity absent from the retained source.
pub unsafe trait Project<K, P = ()>: Sized {
    type Output;

    fn project(live: Proof<(Self, K), Initialized<P>>) -> Self::Output;
}

use crate::depot::{
    capacity,
    index::{Initialized, Stored},
    queue::{
        indexed::keyed,
        links::{Hook, Index},
        resident, tagged,
    },
};
mod proof;

/// # Safety
/// Copies and equality preserve the complete identity and its lifelong direct-address index.
/// `index` is total, numeric and non-reentrant, with no callbacks.
pub unsafe trait Address: Copy + Eq {
    fn index(self) -> usize;
}

/// # Safety
/// Encodings exactly round-trip live identities and indices, excluding `VACANT`.
/// Equality/conversions are total, callback-free and non-reentrant; `index` obeys [`Address`].
pub unsafe trait Key: Copy + Eq {
    type Raw: Copy + Eq;
    const VACANT: Self::Raw;
    fn index(self) -> usize;
    fn into_raw(self) -> Self::Raw;
    fn from_raw(raw: Stored<Self>) -> Self;
}

/// Stored representation of one external forward link.
/// # Safety
/// `NONE` decodes to `None`; present links and live items round-trip exactly.
pub unsafe trait Link: Copy + Eq {
    type Item: Copy + Eq;
    const NONE: Self;
    fn item(self) -> Option<Self::Item>;
    /// Stores one live item without changing its identity.
    fn some(item: Self::Item) -> Self;
}

/// An immutable u32 count retaining its original domain proof.
/// # Safety
/// Every copy reports the same count within MIN..=MAX; count is zero or count - 1 is at most I::MAX.
pub unsafe trait Count<I: Compact = u32>: Copy {
    const MIN: u32 = 0;
    const MAX: u32 = u32::MAX;
    fn count(self) -> capacity::Count;
}

/// # Safety
/// Words select initialized nodes or retained `u32::MAX - lane` heads in fixed disjoint domains.
/// `is_node`/projections are pure and non-reentrant; tagged operations own mutation exclusively.
pub unsafe trait TagStore {
    type Head: tagged::raw::Head;
    type Heads: AsRef<[Self::Head]> + ?Sized;
    fn heads(&self) -> &Self::Heads;
    fn is_node(&self, word: u32) -> bool {
        (u32::MAX - word) as usize >= self.heads().as_ref().len()
    }
    /// # Safety
    /// The index names an initialized node in this exact owner.
    unsafe fn hook(&self, index: Index) -> &tagged::raw::Hook;
}

/// Consumes one exact keyed slot into its next membership phase.
/// # Safety
/// Output preserves or consumes this slot's original owner and root authority.
pub unsafe trait KeyFinish<const LINKED: bool, P = ()>: KeyOwner<P> {}
/// # Safety
/// The exclusive initialized slot, key, hook and FIFO retain their plane and membership through all loans.
/// Projections are pure and non-reentrant. `Address::index(self.key()) == self.parts().0.get()` excludes endpoint tags.
pub unsafe trait KeyOwner<P = ()>: Sized {
    type Key: Address;
    fn key(&self) -> Self::Key;
    fn parts(&self) -> (Index, &keyed::Link<Self::Key, P>);
    fn fifo(&self) -> &keyed::Fifo<Self::Key, P>;
    fn link(live: Proof<(&Self, Index), Initialized<P>>) -> &keyed::Link<Self::Key, P>;
}
/// # Safety
/// Retaining this source preserves its paired initialized storage, live endpoints and link plane.
pub unsafe trait KeySource<P = ()> {
    type Key: Address;
    fn fifo(&self) -> &keyed::Fifo<Self::Key, P>;
}
/// # Safety
/// Encodings through `MAX` are complete, injective, and round-trip exactly.
/// Both conversions are deterministic, non-panicking, and never invoke storage operations using this index domain.
pub unsafe trait Compact: Copy {
    const MAX: u32;
    fn into_raw(self) -> u32;
    /// Reconstructs an identity previously encoded by this domain.
    /// # Safety
    /// `raw <= Self::MAX` and belongs to this index domain.
    unsafe fn from_raw(raw: u32) -> Self;
}

mod arena;
mod front;
mod hooks;
mod links;
mod sealed;
pub use arena::Arena;
pub use front::Front;
pub use hooks::Hooks;
pub use links::Links;
pub(in crate::depot) use sealed::{
    EndsPop, IndexedBlock, IndexedHook, IndexedMeta, IndexedState, QueueBlock, QueueSlot,
    SetSource, SlabCapacity, SlabLinks, SlabSlot,
};

/// An exclusively selected head. Abandoning it leaves the FIFO unchanged.
pub struct Current<'a, T> {
    owner: &'a Links<T>,
    entry: Pin<&'a Entry<T>>,
}

impl<'a, T> Current<'a, T> {
    pub fn get(&self) -> Pin<&Entry<T>> {
        self.entry
    }

    pub fn remove(self) -> Pin<&'a Entry<T>> {
        // SAFETY: head's exclusive loan preserves this selection and its absent predecessor.
        unsafe { self.owner.remove::<true>(self.entry) };
        self.entry
    }
}

/// A structurally pinned intrusive-list node and its caller-owned value.
/// The list never moves or drops the value; remove it before owner movement.
#[repr(C)]
pub struct Entry<T> {
    links: Links<T>,
    value: T,
    pinned: marker::PhantomPinned,
}

impl<T> Entry<T> {
    pub const fn new(value: T) -> Self {
        Self {
            links: Links::new(),
            value,
            pinned: marker::PhantomPinned,
        }
    }

    pub fn value(&self) -> &T {
        &self.value
    }
}

const _: () = {
    assert!(mem::align_of::<Entry<usize>>() == mem::align_of::<usize>());
    assert!(mem::size_of::<Entry<usize>>() == 3 * mem::size_of::<usize>());
};

/// One resident value paired with its stable compact hook.
#[derive(Debug)]
#[repr(C)]
pub struct Node<T> {
    value: T,
    hook: Hook,
}

impl<T> Node<T> {
    pub fn vacant(value: T, index: Index, next: Option<Index>) -> Self {
        Self {
            value,
            hook: Hook::vacant(index, next),
        }
    }

    pub const fn hook(&self) -> &Hook {
        &self.hook
    }
}

impl<T> ops::Deref for Node<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

type Brand<'d, P> = PhantomData<*mut (&'d (), P)>;

#[repr(transparent)]
pub struct Heads<'d, P>(NonZero<u32>, Brand<'d, P>);

pub struct Domain<'d, P>(Heads<'d, P>);
pub struct Plan<'d, P>(Heads<'d, P>);

#[repr(transparent)]
pub struct Published<'d, P>(NonZero<u32>, Brand<'d, P>);

pub struct Row<'d, P, T> {
    pub index: Published<'d, P>,
    pub value: T,
}

#[derive(Clone, Copy, Debug)]
pub enum BuildError {
    BucketCapacity { capacity: NonZero<u32> },
    Allocation(alloc::Error),
}

pub struct Table<'d, P, T> {
    rows: array::raw::Block<MaybeUninit<Row<'d, P, T>>, NonZero<u32>, Cell<u32>>,
    buckets: array::raw::Block<Cell<Option<Published<'d, P>>>, NonZero<usize>>,
    value: PhantomData<*mut T>,
}

pub struct Vacant<'a, 'turn, 'd, P, T> {
    table: &'a Table<'d, P, T>,
    position: NonZero<u32>,
    turn: PhantomData<&'turn mut ()>,
}

impl<P> Copy for Heads<'_, P> {}

impl<P> Clone for Heads<'_, P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P> Heads<'_, P> {
    pub const fn capacity(self) -> NonZero<u32> {
        self.0
    }

    fn count(self) -> NonZero<usize> {
        NonZero::<usize>::MIN.saturating_add(self.0.get() as usize - 1)
    }
}

impl<'d, P> Domain<'d, P> {
    pub fn new<N>(capacity: NonZero<u32>, _: region::Seed<'d, P, N>) -> (Self, Plan<'d, P>) {
        let heads = Heads(capacity, PhantomData);
        (Self(heads), Plan(heads))
    }

    pub const fn heads(&self) -> Heads<'d, P> {
        self.0
    }
}

impl<P> resident::Extent for Domain<'_, P> {
    fn count(self) -> NonZero<usize> {
        self.0.count()
    }
}

impl<P> Copy for Published<'_, P> {}

impl<P> Clone for Published<'_, P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P> Published<'_, P> {
    pub const fn position(self) -> NonZero<u32> {
        self.0
    }

    fn offset(self) -> usize {
        self.0.get() as usize - 1
    }
}

impl<'d, P, T> Table<'d, P, T> {
    pub fn try_new(plan: Plan<'d, P>) -> Result<Self, BuildError> {
        let capacity = plan.0.capacity();
        let rows =
            array::raw::Block::try_new(capacity, Cell::new(0)).map_err(BuildError::Allocation)?;
        let count = plan
            .0
            .count()
            .checked_next_power_of_two()
            .ok_or(BuildError::BucketCapacity { capacity })?;
        let buckets = array::raw::Block::try_new(count, ()).map_err(BuildError::Allocation)?;
        Ok(Self {
            rows,
            buckets: array::raw::Fill::new(buckets).blank(),
            value: PhantomData,
        })
    }

    pub fn bucket(&self, hash: u32) -> &Cell<Option<Published<'d, P>>> {
        let mask = self.buckets.extent().get() - 1;
        unsafe { self.buckets.get_unchecked(hash as usize & mask) }
    }

    pub fn get(&self, index: Published<'d, P>) -> &Row<'d, P, T> {
        unsafe { (*self.rows.as_ptr().add(index.offset())).assume_init_ref() }
    }

    pub fn vacant<'a, 'turn>(
        &'a self,
        _: &'turn mut region::Token<region::Identity<'d>>,
    ) -> Option<Vacant<'a, 'turn, 'd, P, T>> {
        let len = self.rows.state().get();
        if len == self.rows.extent().get() {
            return None;
        }
        Some(Vacant {
            table: self,
            position: NonZero::<u32>::MIN.saturating_add(len),
            turn: PhantomData,
        })
    }
}

impl<'d, P, T> Drop for Table<'d, P, T> {
    fn drop(&mut self) {
        let prefix = self.rows.state().get() as usize;
        let first = self.rows.as_mut_ptr().cast::<Row<'d, P, T>>();
        unsafe { ptr::drop_in_place(ptr::slice_from_raw_parts_mut(first, prefix)) }
    }
}

impl<'a, 'd, P, T> Vacant<'a, '_, 'd, P, T> {
    pub fn insert(self, value: T) -> &'a Row<'d, P, T> {
        let index = Published(self.position, PhantomData);
        let first = self.table.rows.as_ptr().cast_mut();
        let row = unsafe { (*first.add(index.offset())).write(Row { index, value }) };
        self.table.rows.state().set(self.position.get());
        row
    }
}

const _: () = {
    assert!(usize::BITS >= u32::BITS);
    assert!(size_of::<Option<Published<'static, ()>>>() == size_of::<u32>());
};
