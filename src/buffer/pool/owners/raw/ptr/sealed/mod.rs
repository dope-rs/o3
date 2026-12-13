use std::{marker, mem::ManuallyDrop, num, ptr};

use crate::{
    alloc::{
        self,
        sealed::{dealloc, try_new},
    },
    buffer::{
        pool::{
            self,
            owners::{Accounts, Edge, Header, Key, Plain, Resident, Shape, sealed::link},
            state,
        },
        resident, storage,
    },
    mem::rc,
};

mod backing;

/// The header and its initialized slot array. The resident account table is
/// unpublished until it receives its root debit.
pub(in crate::buffer::pool) struct Block<K: crate::buffer::raw::Backing, S> {
    base: ptr::NonNull<Header<K>>,
    tail: ptr::NonNull<Slot<K>>,
    state: marker::PhantomData<S>,
}

impl<L: Into<pool::Layout>, S: state::State> Block<Plain<L>, S>
where
    Plain<L>: crate::buffer::raw::Backing,
{
    pub(in crate::buffer::pool) fn try_new(
        layout: L,
    ) -> Result<Ptr<Plain<L>, S>, alloc::Exhausted> {
        let block = Self::allocate(Shape::new(layout))?;
        Ok(Ptr {
            raw: block.base,
            state: marker::PhantomData,
        })
    }
}

impl<S: state::State> Block<Plain<pool::Layout>, S> {
    pub(in crate::buffer::pool) fn try_seed(
        layout: pool::NonEmpty,
    ) -> Result<Seed<Plain<pool::Layout>, S>, alloc::Exhausted> {
        Ok(Seed(Self::try_new(layout.into_layout())?))
    }
}

/// One freshly initialized nonempty free list before its first acquisition.
#[repr(transparent)]
pub(in crate::buffer::pool) struct Seed<K, S>(pub(in crate::buffer::pool::owners) Ptr<K, S>);

#[repr(transparent)]
#[derive(Debug)]
pub struct Ptr<K, S = state::Uninit> {
    raw: ptr::NonNull<Header<K>>,
    state: marker::PhantomData<(K, S)>,
}

#[derive(Debug)]
#[repr(C, align(8))]
pub(in crate::buffer) struct Slot<K: crate::buffer::raw::Backing = Plain> {
    prefix: storage::raw::Prefix,
    pub(in crate::buffer::pool::owners) backing: K,
}

impl<K: crate::buffer::raw::Backing + Default, S: state::State> Block<K, S> {
    pub(in crate::buffer::pool::owners) fn allocate(
        shape: Shape<K>,
    ) -> Result<Self, alloc::Exhausted> {
        // SAFETY: Shape admits the complete nonempty allocation, header and slot array.
        let base = unsafe { try_new::<Header<K>>(shape.layout(), S::ZEROED) }?;
        let slots = shape.slots();
        // SAFETY: the allocation is exclusively held and still unpublished.
        let mut tail = unsafe {
            base.write(Header::new(shape));
            base.add(1).cast::<Slot<K>>()
        };
        for index in 0..slots {
            // SAFETY: each iteration initializes the next cell of the exact array.
            unsafe {
                tail.write(Slot {
                    prefix: storage::raw::Prefix::empty(link(index + 1, slots)),
                    backing: K::default(),
                });
                tail = tail.add(1);
            }
        }
        Ok(Self {
            base,
            tail,
            state: marker::PhantomData,
        })
    }
}

impl<'d, S: state::State> Block<Resident<'d>, S> {
    pub(in crate::buffer::pool) fn try_seed(
        layout: pool::NonEmpty,
        budget: resident::Budget<'d>,
    ) -> Result<Seed<Resident<'d>, S>, resident::AllocError> {
        Ok(Seed(Self::try_new(layout.into(), budget)?))
    }

    pub(in crate::buffer::pool) fn try_new(
        tally: pool::Tally,
        budget: resident::Budget<'d>,
    ) -> Result<Ptr<Resident<'d>, S>, resident::AllocError> {
        let shape = Shape::<Resident<'d>>::try_new(tally).map_err(resident::AllocError::Layout)?;
        let (layout, limit) = tally.into_parts();
        let charge = budget
            .try_charge(layout.bytes())
            .map_err(resident::AllocError::Budget)?;
        let block = Self::allocate(shape).map_err(resident::AllocError::Exhausted)?;
        // SAFETY: the same tally supplied the account count, shape and complete debit.
        Ok(unsafe { block.account(charge, limit) })
    }

    /// # Safety
    /// The count and debit must be those admitted for this allocation.
    pub(in crate::buffer::pool::owners) unsafe fn account(
        self,
        charge: resident::Charge<'d>,
        limit: u32,
    ) -> Ptr<Resident<'d>, S> {
        // SAFETY: a resident shape places the account table immediately after the slots.
        unsafe {
            self.tail
                .cast::<Accounts<'d>>()
                .write(Accounts::new(charge, limit))
        };
        Ptr {
            raw: self.base,
            state: marker::PhantomData,
        }
    }
}

impl<K: crate::buffer::raw::Backing, S> Seed<K, S> {
    pub(in crate::buffer::pool) fn take<M>(self, root: M) -> (pool::Pool<S, K>, pool::Span<K, M, S>)
    where
        S: state::State,
    {
        // SAFETY: the first slot of this nonempty fresh list is zero.
        let span = unsafe {
            self.0
                .take(Key::FIRST, self.0.header().balance.get() - 1, root)
        };
        (pool::Pool { core: self.0 }, span)
    }

    pub(in crate::buffer::pool) fn into_span(self) -> pool::Span<K, pool::Owned, S> {
        // SAFETY: the nonempty seed transfers its root to its first and only live slot.
        unsafe { self.0.take(Key::FIRST, -1, pool::Owned) }
    }
}

impl<K, S> Ptr<K, S> {
    pub(in crate::buffer::pool::owners) fn header(&self) -> &Header<K> {
        // SAFETY: every issuer retains the published pool for this borrow.
        unsafe { self.raw.as_ref() }
    }

    pub(in crate::buffer::pool) fn available(&self) -> usize {
        self.header().balance.get() as usize
    }

    pub(in crate::buffer::pool) fn shape(&self) -> &Shape<K> {
        &self.header().shape
    }
}

impl<'d, S> Ptr<Resident<'d>, S> {
    pub(in crate::buffer::pool::owners) fn accounts(&self) -> ptr::NonNull<Accounts<'d>> {
        // SAFETY: the resident table follows its complete initialized slot array.
        unsafe {
            self.raw
                .add(1)
                .cast::<Slot<Resident<'d>>>()
                .add(self.shape().slots() as usize)
                .cast()
        }
    }
}

impl<K: crate::buffer::raw::Backing, S> Ptr<K, S> {
    pub(in crate::buffer::pool) fn acquire<M>(
        pool: &pool::Pool<S, K>,
        root: M,
    ) -> Option<pool::Span<K, M, S>>
    where
        S: state::State,
    {
        let header = pool.core.header();
        let key = header.free.head()?;
        Some(unsafe { pool.core.take(key, header.balance.get() - 1, root) })
    }

    /// # Safety
    /// The caller owns this free head and supplies the balance after acquiring
    /// it, including whether the root remains live.
    unsafe fn take<M>(&self, key: Key, balance: i64, root: M) -> pool::Span<K, M, S> {
        use crate::mem::raw::Edge;

        let slot = unsafe { self.ptr(key).as_ref() };
        let header = self.header();
        // SAFETY: the vacant slot has no aliases until the span is published.
        unsafe {
            key.occupy(&header.free, &slot.prefix);
            if K::COUNTED {
                slot.activate();
            }
        }
        header.balance.set(balance);
        pool::Span {
            slots: Self {
                raw: self.raw,
                state: marker::PhantomData,
            },
            key,
            len: 0,
            root,
        }
    }

    pub(in crate::buffer::pool) fn freeze(
        span: pool::Span<K, pool::Owned, S>,
    ) -> pool::Span<K, pool::Owned, pool::Frozen>
    where
        S: state::State,
    {
        let span = ManuallyDrop::new(span);
        pool::Span {
            slots: Ptr {
                raw: span.slots.raw,
                state: marker::PhantomData,
            },
            key: span.key,
            len: span.len,
            root: span.root,
        }
    }

    pub(in crate::buffer::pool) fn data<M>(span: &pool::Span<K, M, S>) -> ptr::NonNull<u8> {
        let shape = span.slots.shape();
        let offset =
            shape.data_offset().get() + span.key.get() as usize * shape.capacity().get() as usize;
        // SAFETY: the published allocation contains every byte of this slot.
        unsafe { span.slots.raw.cast::<u8>().add(offset) }
    }

    fn place<M>(span: &pool::Span<K, M, S>) -> ptr::NonNull<Slot<K>> {
        span.slots.ptr(span.key)
    }

    pub(in crate::buffer::pool) fn entry<M>(
        span: &pool::Span<K, M, S>,
    ) -> (&Slot<K>, ptr::NonNull<Slot<K>>) {
        let slot = Self::place(span);
        // SAFETY: the capability borrow retains this initialized slot.
        (unsafe { slot.as_ref() }, slot)
    }

    pub(in crate::buffer) unsafe fn deallocate(&self) {
        let layout = self.shape().layout();
        // SAFETY: the terminal owner exclusively holds the allocation with its original layout.
        unsafe { dealloc(layout, self.raw) };
    }

    fn ptr(&self, key: Key) -> ptr::NonNull<Slot<K>> {
        // SAFETY: this key was issued from the slot array after this exact header.
        unsafe { self.raw.add(1).cast::<Slot<K>>().add(key.get() as usize) }
    }

    /// # Safety
    /// Called once from Pool::drop, with no further access through the root.
    pub(in crate::buffer::pool) unsafe fn release_root(root: &mut pool::Pool<S, K>) -> usize
    where
        S: state::State,
    {
        let core = &root.core;
        let header = core.header();
        let balance = header.balance.get() - i64::from(header.shape.slots());
        unsafe { core.retire(balance) }
    }

    /// # Safety
    /// The retiring edge supplies the new balance. Zero retires the allocation.
    unsafe fn retire(&self, balance: i64) -> usize {
        if balance == 0 {
            let slots = self.shape().slots() as usize;
            unsafe {
                K::release(Self {
                    raw: self.raw,
                    state: marker::PhantomData,
                })
            };
            slots
        } else {
            self.header().balance.set(balance);
            0
        }
    }
}

impl<K: crate::buffer::raw::Backing> Slot<K> {
    /// # Safety
    /// This address is an active slot belonging to a published pool of this kind.
    pub(in crate::buffer::pool::owners) unsafe fn locate(
        pointer: ptr::NonNull<Self>,
    ) -> (Ptr<K, ()>, Key) {
        // SAFETY: the live prefix holds its exact slot index.
        let key = unsafe { Key::new(pointer.as_ref().prefix.word()) };
        let offset = size_of::<Header<K>>() + key.get() as usize * size_of::<Self>();
        // SAFETY: reversing this slot's actual offset retains the allocation's provenance.
        let raw = unsafe { pointer.cast::<u8>().sub(offset).cast() };
        (
            Ptr {
                raw,
                state: marker::PhantomData,
            },
            key,
        )
    }

    /// # Safety
    /// The prefix belongs to an active slot in the exact published backing.
    pub(in crate::buffer) unsafe fn capacity(pointer: ptr::NonNull<Self>) -> num::NonZero<u32> {
        unsafe { Self::locate(pointer) }.0.shape().capacity()
    }

    pub(in crate::buffer::pool) unsafe fn release_span<M, S>(
        span: &mut pool::Span<K, M, S>,
    ) -> usize {
        // SAFETY: Span::drop transfers this exact live slot edge once.
        unsafe { Self::release(Ptr::place(span), &span.slots, span.key) }
    }

    /// # Safety
    /// The caller transfers one live edge at `core.ptr(key)`, the supplied slot.
    pub(in crate::buffer::pool::owners) unsafe fn release<S>(
        slot: ptr::NonNull<Self>,
        core: &Ptr<K, S>,
        key: Key,
    ) -> usize {
        use crate::mem::raw::Edge;

        // SAFETY: the caller owns this edge; only a counted backing can have aliases.
        if K::COUNTED && unsafe { slot.as_ref().release() } != rc::Release::Last {
            return 0;
        }
        // SAFETY: all counted aliases are gone or the span was already exclusive.
        unsafe { Self::recycle(slot, core, key) }
    }

    unsafe fn recycle<S>(slot: ptr::NonNull<Self>, core: &Ptr<K, S>, key: Key) -> usize {
        let header = core.header();
        let balance = header.balance.get() + 1;
        if balance > 0 {
            // SAFETY: the root can acquire again only in this case. The last
            // edge owns this prefix until it is published on the free list.
            unsafe { key.recycle(&header.free, &slot.as_ref().prefix) };
        }
        // SAFETY: an attached pool has a positive balance after this return.
        // For a detached pool, zero means the last occupied slot has returned.
        unsafe { core.retire(balance) }
    }
}

// SAFETY: each slot retains the count embedded in its prefix.
unsafe impl<K: crate::buffer::raw::Backing> crate::mem::raw::Edge for Slot<K> {
    fn count(&self) -> &crate::mem::raw::Count {
        crate::mem::raw::Edge::count(&self.prefix)
    }
}

// SAFETY: the last edge retains its exact allocation through slot recycling.
unsafe impl<K: crate::buffer::raw::Backing> crate::mem::raw::Target for Slot<K> {
    unsafe fn destroy(slot: ptr::NonNull<Self>) {
        // SAFETY: the transferred terminal slot still contains its published key.
        unsafe {
            let (core, key) = Self::locate(slot);
            Self::recycle(slot, &core, key);
        }
    }
}

// SAFETY: the cloned owner retains this slot with the same backing and root mode.
unsafe impl<K: crate::buffer::raw::Backing, M> crate::buffer::raw::Retain for Edge<K, M> {
    fn try_retain(&self) -> Result<Self, rc::Error> {
        Ok(Self {
            slot: self.slot.try_clone()?,
            mode: marker::PhantomData,
        })
    }
}

impl<K: crate::buffer::raw::Backing> Slot<K> {
    pub(in crate::buffer::pool::owners) fn resident<M>(edge: &Edge<K, M>) -> usize {
        // SAFETY: this owner retains the original published slot pointer.
        unsafe { Self::capacity(edge.slot.as_ptr()) }.get() as usize
    }

    pub(in crate::buffer::pool::owners) fn share<M, S>(span: pool::Span<K, M, S>) -> Edge<K, M> {
        use crate::mem::raw::Edge as _;

        let span = ManuallyDrop::new(span);
        let slot = Ptr::place(&span);
        // SAFETY: a counted span transfers its live edge. An exclusive uncounted
        // span establishes that edge before publishing the same slot and root mode.
        unsafe {
            if !K::COUNTED {
                slot.as_ref().activate();
            }
            Edge {
                slot: crate::mem::raw::Owner::from_raw(slot),
                mode: marker::PhantomData,
            }
        }
    }
}
