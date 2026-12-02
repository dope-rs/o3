//! Shared storage proofs and operations that consume their exact owning capabilities.

use std::{cell, marker, mem, num::NonZero, ops, pin, ptr, slice};

use crate::alloc::{self, array};

pub use proof::Proof;
pub(in crate::depot) use proof::{ChainCount, Numeric, Sealed};

/// # Safety
/// The output retains the source's ownership, lifetime, exact slot, state, and plane.
/// Borrowed outputs cannot create ownership or exclusivity absent from the retained source.
pub unsafe trait Project<K, P = ()> {
    type Output;
    /// # Safety
    /// This key names an initialized slot in this exact retained source and plane.
    /// All ownership and state invariants specified by P hold for the retained operation.
    unsafe fn project(self, key: K) -> Self::Output;
}

use crate::depot::{
    arena::{
        self,
        linked::{
            self,
            fifo::{self, ends},
            head,
        },
        pool::shared,
    },
    capacity,
    index::{Initialized, Stored, bitmap, set},
    queue::{
        indexed::keyed,
        links::{Hook, Index},
        pool, ring, tagged,
    },
};
mod proof;

impl crate::alloc::raw::Empty<capacity::Count> {
    // SAFETY: Count::EMPTY is zero and its Extent implementation preserves that count.
    pub const EMPTY: Self = unsafe { Self::assume(capacity::Count::EMPTY) };
}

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
    /// # Safety
    /// The retained identity is live in this exact destination domain with unchanged identity.
    unsafe fn rebuild<K: Key<Raw = Self::Raw>>(stored: Stored<K>) -> Self {
        // SAFETY: the caller preserves the emitted identity in this destination domain.
        Self::from_raw(unsafe { Stored::new(stored.into_raw()) })
    }
}

/// Stored representation of one external forward link.
/// # Safety
/// `NONE` decodes to `None`; present links and live items round-trip exactly.
pub unsafe trait Link: Copy + Eq {
    type Item: Copy + Eq;
    const NONE: Self;
    fn item(self) -> Option<Self::Item>;
    /// Stores one live item without changing its identity.
    /// # Safety
    /// `item` must be live in this link's exact domain.
    unsafe fn some(item: Self::Item) -> Self;
}

unsafe impl<Tag> Link for linked::raw::Index<Tag> {
    type Item = Self;

    const NONE: Self = Self::NONE;

    fn item(self) -> Option<Self> {
        (self != Self::NONE).then_some(self)
    }

    unsafe fn some(item: Self) -> Self {
        item
    }
}

/// # Safety
/// The retained owner initializes this key and satisfies every ownership and state invariant of P.
/// Shared source loans preserve those obligations without creating exclusive authority.
pub unsafe trait Source<P = ()>: Sized {
    type Key: Copy;
    fn key(&self) -> Self::Key;
}

/// # Safety
/// Dense ordinal values bijectively map to `0..=MAX`; conversions are inverse and `ZERO` maps to zero.
/// In-domain conversions return normally without callbacks or storage reentry.
pub unsafe trait Word: Copy + Eq {
    const ZERO: Self;
    const MAX: NonZero<usize>;
    fn offset(self) -> usize;
    /// # Safety
    /// `offset` must not exceed [`Self::MAX`].
    unsafe fn from_offset(offset: usize) -> Self;
}

mod endpoint;
pub(in crate::depot) use endpoint::{EndpointHook, Neighbor};
/// # Safety
/// Planes stay stationary and initialized with exact shapes, zero tail bits, and exact nonzero-child summaries.
/// Mutation preserves this; projections return normally without mutation or reentry.
pub unsafe trait Words<W: bitmap::Width = usize> {
    type Plane: Copy;
    type Size: Copy + Into<u32>;

    fn shape(&self) -> bitmap::Shape<Self::Size, W>;
    fn words(&self, plane: Self::Plane) -> &[bitmap::Word<W>];

    fn row(entry: bitmap::raw::Row<&Self, (), (), W>, plane: Self::Plane) -> &[bitmap::Word<W>]
    where
        Self: Sized,
    {
        (*entry.source()).words(plane)
    }
}

// SAFETY: the borrow retains the same source, planes, and immutable shape.
unsafe impl<W: bitmap::Width, S: Words<W>> Words<W> for &S {
    type Plane = S::Plane;
    type Size = S::Size;

    fn shape(&self) -> bitmap::Shape<Self::Size, W> {
        S::shape(self)
    }

    fn words(&self, plane: Self::Plane) -> &[bitmap::Word<W>] {
        S::words(self, plane)
    }
    fn row(entry: bitmap::raw::Row<&Self, (), (), W>, plane: Self::Plane) -> &[bitmap::Word<W>] {
        // SAFETY: dereferencing this borrow preserves its exact source and bound.
        let position = entry.position();
        S::row(
            bitmap::raw::Row::from_source(unsafe {
                crate::depot::raw::Proof::new((*entry.source, position))
            }),
            plane,
        )
    }
}

// SAFETY: the exclusive borrow retains the same stationary source and planes.
unsafe impl<W: bitmap::Width, S: Words<W>> Words<W> for &mut S {
    type Plane = S::Plane;
    type Size = S::Size;

    fn shape(&self) -> bitmap::Shape<Self::Size, W> {
        S::shape(self)
    }

    fn words(&self, plane: Self::Plane) -> &[bitmap::Word<W>] {
        S::words(self, plane)
    }
    fn row(entry: bitmap::raw::Row<&Self, (), (), W>, plane: Self::Plane) -> &[bitmap::Word<W>] {
        // SAFETY: this reborrow retains the original exclusive owner's domain.
        let position = entry.position();
        S::row(
            bitmap::raw::Row::from_source(unsafe {
                crate::depot::raw::Proof::new((&**entry.source, position))
            }),
            plane,
        )
    }
}
mod hooks;
pub use hooks::Hooks;

/// An immutable u32 count retaining its original domain proof.
/// # Safety
/// Every copy reports the same count within MIN..=MAX; count is zero or count - 1 is at most I::MAX.
pub unsafe trait Count<I: Compact = u32>: Copy {
    const MIN: u32 = 0;
    const MAX: u32 = u32::MAX;
    fn count(self) -> capacity::Count;
}

/// Native positions in the fixed domain `0..N`.
/// # Safety
/// Values must identify positions below `N` bijectively; reconstruction is inverse.
pub unsafe trait BitIndex<const N: usize>: Copy {
    fn index(self) -> usize;
    /// # Safety
    /// The position must be below `N`, and `N` must be at most sixteen.
    unsafe fn from_index(index: usize) -> Self;
}

/// A retained capability for one stationary set owner.
/// # Safety
/// Projections are pure; every projection and move retains the same live owner, extent, and lifetime.
pub unsafe trait SetSource<Tag, Raw, const N: usize> {
    type Mode;

    fn planes(&self) -> &set::State<Tag, Raw, N, Self::Mode>;
}

/// A storage owner whose exclusive borrow excludes every other plane access.
/// # Safety
/// No independent handle may access these words while this owner is exclusively borrowed.
pub unsafe trait Bitmap<W: bitmap::Width = usize>: Words<W> {}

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
/// The exact backing and initialized logical range of one ring.
/// # Safety
/// State and backing agree: capacity fits Word, head is bounded, and `0..len` is initialized.
pub unsafe trait RingStore {
    type Item;
    type Word: Word;
    fn state(&self) -> ring::State<Self::Word>;
    fn capacity(&self) -> usize;
    fn entries(&self) -> *const mem::MaybeUninit<Self::Item>;
}
/// Exclusive access to the state and disjoint backing of one ring.
/// # Safety
/// Projection returns normally with this owner's exact state and complete backing of length RingStore::capacity.
pub unsafe trait RingEdit: crate::depot::raw::RingStore {
    /// Lends the two initialized runs under one exclusive owner loan.
    /// # Safety
    /// Preserve owner invariants after mutation, unless terminal ownership prevents reuse.
    unsafe fn slices_mut(&mut self) -> (&mut [Self::Item], &mut [Self::Item]) {
        // SAFETY: RingEdit retains the exact initialized logical range;
        // the physical runs are disjoint under the complete exclusive owner loan.
        unsafe {
            let (state, entries) = self.parts_mut();
            let (start, [front, back]) = state.prefix(entries.len(), state.len());
            let entries = entries.as_mut_ptr().cast::<Self::Item>();
            (
                slice::from_raw_parts_mut(entries.add(start), front),
                slice::from_raw_parts_mut(entries, back),
            )
        }
    }

    fn push<const FRONT: bool>(vacant: ring::Vacant<'_, Self>, value: Self::Item) {
        // SAFETY: consuming vacancy retains the complete exclusive owner and one spare slot.
        unsafe {
            let (state, entries) = vacant.into_source().parts_mut();
            let index = state.push::<FRONT>(entries.len());
            (*entries.as_mut_ptr().add(index)).write(value);
        }
    }

    /// # Safety
    /// Preserve state, initialization, and ownership invariants unless terminal ownership prevents reuse.
    unsafe fn parts_mut(
        &mut self,
    ) -> (
        &mut ring::State<Self::Word>,
        &mut [mem::MaybeUninit<Self::Item>],
    );

    /// # Safety
    /// The caller retains an exclusive nonempty owner and must preserve its metadata.
    /// Implementations must retain this exact owner and its initialized front.
    unsafe fn front_raw(&mut self) -> ring::Front<'_, Self> {
        unsafe { ring::Front::new(self) }
    }

    /// # Safety
    /// The exclusive owner has spare capacity; the caller must preserve its metadata.
    /// Implementations must retain this exact owner and its vacancy.
    unsafe fn vacant_raw(&mut self) -> ring::Vacant<'_, Self> {
        unsafe { ring::Vacant::new(self) }
    }

    /// # Safety
    /// Consume both initialized runs once without outstanding loans or reentry.
    /// Clear their state before reuse, or finish destruction without revisiting them.
    unsafe fn drop_values(&mut self) {
        if mem::needs_drop::<Self::Item>() {
            // SAFETY: this exclusive owner retains both disjoint initialized runs.
            let (front, back) = unsafe { self.slices_mut() };
            unsafe {
                ptr::drop_in_place(front);
                ptr::drop_in_place(back);
            }
        }
    }
}
/// # Safety
/// Thread-confined projections/publication return normally without reentry; shared mutation lends no residents.
pub unsafe trait RingCell: crate::depot::raw::RingStore {
    /// # Safety
    /// The state describes this exact backing's initialized range.
    unsafe fn publish(&self, state: ring::State<Self::Word>);

    fn take_front(&self) -> Option<Self::Item> {
        let mut state = self.state();
        if state.is_empty() {
            return None;
        }
        let index = unsafe { state.pop_front(self.capacity()) };
        let value = unsafe { self.entries().add(index).read().assume_init() };
        unsafe { self.publish(state) };
        Some(value)
    }

    /// # Safety
    /// This operation owns one spare slot with no running in-place destructor
    /// and cannot be reentered before publication.
    unsafe fn insert<const FRONT: bool>(&self, value: Self::Item) {
        let mut state = self.state();
        let index = unsafe { state.push::<FRONT>(self.capacity()) };
        unsafe {
            self.entries()
                .cast_mut()
                .add(index)
                .write(mem::MaybeUninit::new(value))
        };
        unsafe { self.publish(state) };
    }
}

// SAFETY: state and backing are disjoint parts of this exact exclusive owner.
unsafe impl<T> crate::depot::raw::RingEdit for ring::Fifo<T> {
    unsafe fn parts_mut(&mut self) -> (&mut ring::State<u32>, &mut [mem::MaybeUninit<T>]) {
        (&mut self.state, &mut self.block)
    }
}

// SAFETY: operations publish synchronously and never lend resident references.
unsafe impl<T> crate::depot::raw::RingCell for ring::Pool<T> {
    unsafe fn publish(&self, state: ring::State<u32>) {
        self.state.set(state);
    }
}

// SAFETY: exclusive ownership rules out shared mutations of this disjoint state and backing.
unsafe impl<T> crate::depot::raw::RingEdit for ring::Pool<T> {
    unsafe fn parts_mut(&mut self) -> (&mut ring::State<u32>, &mut [mem::MaybeUninit<T>]) {
        (self.state.get_mut(), &mut self.block)
    }
}

// SAFETY: this owner initializes exactly its state's logical range in block.
unsafe impl<T> crate::depot::raw::RingStore for ring::Fifo<T> {
    type Item = T;
    type Word = u32;

    fn state(&self) -> ring::State<u32> {
        self.state
    }
    fn capacity(&self) -> usize {
        self.capacity()
    }
    fn entries(&self) -> *const mem::MaybeUninit<T> {
        self.block.as_ptr()
    }
}

// SAFETY: the shared cell owns exactly the initialized range described by state.
unsafe impl<T> crate::depot::raw::RingStore for ring::Pool<T> {
    type Item = T;
    type Word = u32;
    fn state(&self) -> ring::State<u32> {
        self.state.get()
    }
    fn capacity(&self) -> usize {
        self.capacity()
    }
    fn entries(&self) -> *const mem::MaybeUninit<T> {
        self.block.as_ptr()
    }
}

/// Detaches one exact external head slot.
/// # Safety
/// Returns that item's stored successor after detaching the supplied live item.
pub unsafe trait HeadPop<L: Link, I = ()>: Sized {
    type Output;
    /// # Safety
    /// `item` is the exact live slot owned by this transition.
    unsafe fn pop(self, item: L::Item, input: I) -> (L, Self::Output);
    /// # Safety
    /// This transition owns this exact current front and cannot reenter its head.
    unsafe fn apply(self, front: head::Front<'_, L>, input: I) -> Self::Output {
        unsafe { front.pop(self, input) }
    }
}

/// Publishes one exact detached external slot.
/// # Safety
/// Stores `head` in that detached slot before returning its exact live identity.
pub unsafe trait HeadPush<L: Link, I = ()>: Sized {
    /// # Safety
    /// This transition and `input` own the exact detached slot returned.
    unsafe fn push(self, input: I, head: L) -> L::Item;
    /// # Safety
    /// This transition owns a detached slot in this exact head's storage and cannot reenter it.
    unsafe fn apply(self, head: &head::Cell<L>, input: I) {
        let item = unsafe { self.push(input, head.raw()) };
        head.0.set(unsafe { L::some(item) });
    }
}

/// Consumes one exact keyed slot into its next membership phase.
/// # Safety
/// Output preserves or consumes this slot's original owner and root authority.
pub unsafe trait KeyFinish<const LINKED: bool, P = ()>: Sized {
    type Output;
    /// # Safety
    /// The selected slot is a member when LINKED and canonically detached otherwise.
    unsafe fn finish(self) -> Self::Output;
}
/// # Safety
/// This exclusive root retains the exact initialized slot/key/link/FIFO; its index excludes endpoint tags.
/// Pure, non-reentrant projections and escaping loans preserve authority, membership and the exact plane.
pub unsafe trait KeyOwner<P = ()>: Sized {
    type Key: Address;
    type Fifo;
    fn parts(&self) -> (Self::Key, &keyed::Link<Self::Key, P>);
    fn fifo(&self) -> &Self::Fifo;
    fn link(live: Proof<(&Self, Index), Initialized<P>>) -> &keyed::Link<Self::Key, P>;
}
/// # Safety
/// Routing preserves this exact live slot, vacancy and exclusive root in its destination FIFO.
pub unsafe trait KeyRoute<P = ()>: KeyOwner<P> {
    type Target: KeyOwner<P, Key = Self::Key, Fifo = Self::Fifo>;
    /// # Safety
    /// This slot must be detached before changing its eligible FIFO.
    unsafe fn route(self) -> Self::Target;
}
/// # Safety
/// Retaining this source preserves its paired initialized storage, live endpoints and link plane.
pub unsafe trait KeySource<P = ()> {
    type Key: Address;
    fn fifo(&self) -> &keyed::Fifo<Self::Key, P>;
}
/// # Safety
/// Shared traversal preserves membership, links and identities.
/// Projection returns the exact initialized slot's link without changing or reentering the topology.
pub unsafe trait KeyRead<P = ()>: KeySource<P> {
    fn link(live: Proof<(&Self, Index), Initialized<P>>) -> &keyed::Link<Self::Key, P>;
}
/// # Safety
/// Every FIFO edge is live in this exact owner; selection retains its exclusive authority.
pub unsafe trait KeyPlane<P = ()>:
    KeySource<P, Key = <Self::Slot as KeyOwner<P>>::Key> + Sized
{
    type Slot: KeyOwner<P, Fifo = keyed::Fifo<Self::Key, P>>;
    fn select(slot: Proof<(Self, Index), Initialized<P>>) -> Self::Slot;
}
/// # Safety
/// Both disjoint FIFOs retain their exact initialized storage, plane and membership exclusively.
pub unsafe trait KeyJoin<P = ()>: KeySource<P> {
    fn target(&self) -> &keyed::Fifo<Self::Key, P>;
    fn link(live: Proof<(&Self, Index), Initialized<P>>) -> &keyed::Link<Self::Key, P>;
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

/// # Safety
/// The exact lane retains one available slot under TRACK until insertion.
/// The retained source stays initialized, immutable and disjoint from the claimed field.
pub unsafe trait PoolInsert<'a, const TRACK: bool = true>: Sized {
    type Item: Copy + 'a;
    type State: 'a;
    /// # Safety
    /// The returned lane and source retain this admission through publication.
    unsafe fn into_parts(
        self,
    ) -> (
        pool::raw::Lane<'a, Self::Item, Self::State, TRACK>,
        &'a Self::Item,
    );
}
mod queues;
pub(in crate::depot) use queues::{QueueBlock, QueueSlot};
mod slabs;
mod slabslot;
pub(in crate::depot) use slabslot::{SlabCapacity, SlabLinks, SlabSlot};
mod indexed;
pub(in crate::depot) use indexed::{IndexedBlock, IndexedHook, IndexedMeta, IndexedState};
mod lanes;
pub(in crate::depot) use lanes::LaneStore;

/// A structurally pinned intrusive-list node and its caller-owned value.
/// The list never moves or drops the value; remove it before owner movement.
#[repr(C)]
pub struct Entry<T> {
    previous: cell::Cell<Option<ptr::NonNull<Entry<T>>>>,
    next: cell::Cell<Option<ptr::NonNull<Entry<T>>>>,
    value: T,
    pinned: marker::PhantomPinned,
}

impl<T> Entry<T> {
    pub const fn new(value: T) -> Self {
        Self {
            previous: cell::Cell::new(None),
            next: cell::Cell::new(None),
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

/// Intrusive list links without length tracking.
pub struct Links<T> {
    head: cell::Cell<Option<ptr::NonNull<Entry<T>>>>,
    tail: cell::Cell<Option<ptr::NonNull<Entry<T>>>>,
}

impl<T> Default for Links<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Links<T> {
    pub const fn new() -> Self {
        Self {
            head: cell::Cell::new(None),
            tail: cell::Cell::new(None),
        }
    }

    pub fn front(&self) -> Option<pin::Pin<&Entry<T>>> {
        self.head.get().map(|entry| {
            // SAFETY: linked entries remain pinned and live until removal.
            unsafe { pin::Pin::new_unchecked(entry.as_ref()) }
        })
    }

    pub fn is_empty(&self) -> bool {
        self.head.get().is_none()
    }

    /// Links one pinned entry at the back.
    /// # Safety
    /// `entry` is unlinked; keep it pinned and live through removal and all borrows returned by `front`.
    pub unsafe fn push_back(&self, entry: pin::Pin<&Entry<T>>) {
        let node = entry.get_ref();
        let entry = ptr::NonNull::from(node);
        let previous = self.tail.get();
        node.previous.set(previous);
        node.next.set(None);
        if let Some(previous) = previous {
            unsafe { previous.as_ref() }.next.set(Some(entry));
        } else {
            self.head.set(Some(entry));
        }
        self.tail.set(Some(entry));
    }

    /// Unlinks without moving the value; insertion overwrites the unread detached links.
    /// # Safety
    /// `entry` is currently linked in this exact list.
    pub unsafe fn remove(&self, entry: pin::Pin<&Entry<T>>) {
        let node = entry.get_ref();
        let previous = node.previous.get();
        let next = node.next.get();
        if let Some(previous) = previous {
            unsafe { previous.as_ref() }.next.set(next);
        } else {
            self.head.set(next);
        }
        if let Some(next) = next {
            unsafe { next.as_ref() }.previous.set(previous);
        } else {
            self.tail.set(previous);
        }
    }
}

const _: () = assert!(mem::size_of::<Links<usize>>() == 2 * mem::size_of::<usize>());

/// Consumes a retained interior proof that already excludes live borrows.
///
/// The predicate carries the exclusivity obligation, so interior admission
/// needs the same single check the predicate already performed at its source.
pub trait Admit {
    type Output;

    fn admit(self) -> Self::Output;
}

/// Fixed node arena for compact external list and FIFO owners.
pub struct Arena<T, Tag = (), const TRACK: bool = true> {
    pub(in crate::depot) inner: linked::raw::Store<T>,
    domain: marker::PhantomData<fn(Tag) -> Tag>,
}

impl<T, Tag, const TRACK: bool> Arena<T, Tag, TRACK> {
    pub fn try_new(capacity: usize) -> Result<Self, alloc::Error> {
        let capacity = linked::raw::Capacity::new(capacity)?;
        let bundle = capacity.bundle();
        let nodes = bundle.try_allocate()?.root();
        Ok(Self {
            inner: unsafe { capacity.bind(nodes) },
            domain: marker::PhantomData,
        })
    }

    pub fn value<'a, P>(live: Proof<(&'a Self, linked::raw::Index<Tag>), Initialized<P>>) -> &'a T {
        let (arena, index) = live.into_inner();
        unsafe { arena.inner.value(index) }
    }
}

impl<T, const TRACK: bool> Arena<T, (), TRACK> {
    /// # Safety
    /// The ends retain one unchanged live partition in this arena for the borrow.
    pub unsafe fn fifo_iter<'a>(
        &'a self,
        ends: &'a ends::Exclusive<linked::raw::Index>,
    ) -> linked::Iter<'a, T> {
        unsafe { linked::Iter::new(&self.inner, ends.head_raw()) }
    }

    /// # Safety
    /// The ends retain one unchanged live partition in this arena for the borrow.
    pub unsafe fn fifo_front<'a>(
        &'a self,
        ends: &'a ends::Exclusive<linked::raw::Index>,
    ) -> Option<(linked::raw::Index, &'a T)> {
        let index = ends.head()?;
        Some((
            index,
            Self::value(unsafe { Proof::<_, Initialized<()>>::new((self, index)) }),
        ))
    }

    pub fn fifo_detach<'a>(
        proof: Proof<
            (
                (&'a Self, &mut ends::Exclusive<linked::raw::Index>),
                linked::raw::Index,
            ),
            fifo::Detach,
        >,
    ) -> linked::raw::Live<T, linked::raw::Borrow<'a, T, TRACK>> {
        let ((arena, ends), index) = proof.into_inner();
        unsafe { ends.unlink(&arena.inner, index) };
        unsafe { linked::raw::Live::detached(linked::raw::Borrow(&arena.inner), index) }
    }

    /// # Safety
    /// One unused node in this exact arena remains reserved through this call.
    /// When TRACK is false, its external credit outlives insertion or cancellation.
    pub unsafe fn reserve(&self) -> linked::raw::Vacant<T, linked::raw::Borrow<'_, T, TRACK>> {
        unsafe { linked::raw::Vacant::reserve(linked::raw::Borrow(&self.inner)) }
    }
}

impl<T, Tag> Arena<T, Tag> {
    pub fn available(&self) -> usize {
        self.inner.available()
    }

    pub fn try_reserve(
        &self,
        count: capacity::Count,
    ) -> Result<linked::raw::Reserve<T, &linked::raw::Store<T>, Tag>, capacity::Shortage> {
        linked::raw::Reserve::try_new(&self.inner, count)
    }

    pub fn vacant(&self) -> Option<linked::raw::Vacant<T, &'_ linked::raw::Store<T>, Tag>> {
        linked::raw::Vacant::try_new(&self.inner)
    }

    pub fn permit(&mut self) -> Option<linked::raw::Permit<'_, T, Tag>> {
        linked::raw::Permit::try_new(&mut self.inner)
    }

    /// # Safety
    /// `back` remains live in this exact node set.
    pub unsafe fn back_mut(&mut self, back: fifo::Back<Tag>) -> &mut T {
        unsafe { &mut *self.inner.value_ptr(back.into_index()) }
    }

    /// # Safety
    /// `state` owns one acyclic live partition in this exact node set.
    pub unsafe fn iter<'a>(&'a self, state: &'a head::List<Tag>) -> linked::Iter<'a, T, Tag> {
        unsafe { state.iter(&self.inner) }
    }

    /// # Safety
    /// `state` owns one acyclic live partition in this exact node set.
    pub unsafe fn cursor<'a>(
        &'a self,
        state: &'a mut head::List<Tag>,
    ) -> linked::raw::Cursor<'a, T, Tag> {
        unsafe { state.cursor(&self.inner) }
    }

    /// # Safety
    /// `state` owns one acyclic live partition in this exact node set.
    pub unsafe fn front_entry<'a, 'b>(
        &'a self,
        state: &'b mut head::List<Tag>,
    ) -> Option<linked::raw::Entry<'a, 'b, T, Tag>> {
        unsafe { state.front_entry(&self.inner) }
    }

    /// # Safety
    /// `state` owns one acyclic live partition in this exact node set.
    pub unsafe fn pop_front(&self, state: &mut head::List<Tag>) -> Option<T> {
        Some(unsafe { state.front_entry(&self.inner) }?.pop())
    }

    /// # Safety
    /// `state` owns one acyclic live partition in this exact node set.
    pub unsafe fn queue<'a>(
        &'a self,
        state: &'a mut fifo::Fifo<Tag>,
    ) -> linked::raw::Bound<'a, T, Tag> {
        unsafe { linked::raw::Bound::new(state, &self.inner) }
    }
}

impl<T, Tag, const TRACK: bool> Drop for Arena<T, Tag, TRACK> {
    fn drop(&mut self) {
        unsafe { self.inner.drop_values() };
        let bundle = self.inner.capacity().bundle();
        unsafe { bundle.deallocate(self.inner.pointer().cast()) };
    }
}

const _: [(); mem::size_of::<Arena<u64>>()] = [(); 3 * mem::size_of::<usize>()];

/// One resident value paired with its stable compact hook.
#[derive(Debug)]
#[repr(C)]
pub struct Node<T> {
    value: T,
    hook: Hook,
}

impl<T> Node<T> {
    pub fn vacant(value: T, index: u32, next: u32) -> Self {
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

#[derive(Clone, Copy)]
pub enum StagedPhase {
    Vacant,
    Queued,
    Parked,
}

/// Raw fields governed by the original slot's initialization and exclusive loans.
#[repr(C)]
pub struct StagedNode<K, Q, P> {
    value: cell::UnsafeCell<mem::MaybeUninit<arena::raw::StagedValue<K, Q, P>>>,
    pub hook: Hook,
    pub phase: cell::Cell<StagedPhase>,
}

impl<K, Q, P> StagedNode<K, Q, P> {
    pub fn init<S>(
        mut block: array::raw::Block<mem::MaybeUninit<Self>, capacity::Count, S>,
    ) -> array::raw::Block<Self, capacity::Count, S> {
        for (index, node) in block.iter_mut().enumerate() {
            Self::write(node, index as u32);
        }
        // SAFETY: Count bounds every index; the pass initialized the complete extent.
        unsafe { block.assume_init() }
    }

    pub fn write(storage: &mut mem::MaybeUninit<Self>, index: u32) -> &mut Self {
        let node = storage.as_mut_ptr();
        // SAFETY: value is MaybeUninit; only the two metadata fields need initialization.
        unsafe {
            (&raw mut (*node).hook).write(Hook::vacant(index, Index::END));
            (&raw mut (*node).phase).write(cell::Cell::new(StagedPhase::Vacant));
            &mut *node
        }
    }

    /// # Safety
    /// This exclusive queued node retains K/Q; no observer intervenes before destination publication.
    pub unsafe fn park(&self, value: P) -> Q {
        let previous = unsafe { self.queued_ptr().read() };
        unsafe { self.store_parked(value) };
        previous
    }

    /// # Safety
    /// This exclusive queued node retains K/Q through destination publication.
    pub unsafe fn set_parked(&self, value: P)
    where
        Q: Copy,
    {
        unsafe { self.store_parked(value) };
    }

    unsafe fn store_parked(&self, value: P) {
        unsafe { self.parked_ptr().write(value) };
        self.phase.set(StagedPhase::Parked);
    }

    /// # Safety
    /// This exclusive parked node retains K/P; no observer intervenes before destination publication.
    pub unsafe fn queue(&self, value: Q) -> P {
        let previous = unsafe { self.parked_ptr().read() };
        unsafe { self.queued_ptr().write(value) };
        self.phase.set(StagedPhase::Queued);
        previous
    }

    /// Projects storage; the original slot loan governs every access and consumption.
    pub fn key_ptr(&self) -> *mut K {
        let payload = self.value.get().cast::<arena::raw::StagedValue<K, Q, P>>();
        // SAFETY: this projects a field without borrowing an uninitialized key.
        unsafe { (&raw mut (*payload).key).cast() }
    }

    fn value_ptr(&self) -> *mut arena::raw::Value<Q, P> {
        let payload = self.value.get().cast::<arena::raw::StagedValue<K, Q, P>>();
        // SAFETY: this projects the original union without selecting or borrowing a member.
        unsafe { &raw mut (*payload).value }
    }

    /// Projects Q storage; reads require initialized Q under the original slot loan.
    pub fn queued_ptr(&self) -> *mut Q {
        self.value_ptr().cast()
    }

    /// Projects P storage; reads require initialized P under the original slot loan.
    pub fn parked_ptr(&self) -> *mut P {
        self.value_ptr().cast()
    }

    /// # Safety
    /// The caller exclusively owns this initialized key and Q, and consumes them once.
    pub unsafe fn drop_queued(&self) {
        unsafe {
            self.key_ptr().drop_in_place();
            self.queued_ptr().drop_in_place();
        }
    }

    /// # Safety
    /// The caller exclusively owns this initialized key and P, and consumes them once.
    pub unsafe fn drop_parked(&self) {
        unsafe {
            self.key_ptr().drop_in_place();
            self.parked_ptr().drop_in_place();
        }
    }
}

/// # Safety
/// The implementation updates only its original native endpoint owner.
pub unsafe trait EndsPop<L: Link> {
    /// # Safety
    /// `next` is the stored successor of the just-detached current front.
    unsafe fn advance(self, next: L);
}

// SAFETY: every resident slot owns exactly this reference domain while active.
unsafe impl<T> crate::mem::raw::Edge for shared::Resident<T> {
    fn count(&self) -> &crate::mem::raw::Count {
        &self.references
    }
}
