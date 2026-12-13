use crate::{
    alloc::{self, tail},
    buffer::{
        self, resident,
        storage::provided::{self, Loan, Mode, Sealed, sealed, view},
    },
    mem::{self, Rejected, slot},
};
use std::{
    cell, marker,
    mem::{MaybeUninit, forget, needs_drop, offset_of, size_of},
    num::NonZeroU32,
    ptr,
    slice::Iter,
};

mod domain;
mod layout;
mod owner;
mod slice;
mod turn;

use domain::Phase;
pub(super) use domain::{Data, Domain, Entry};
pub use layout::Layout;
pub use owner::Owner;
pub(in crate::buffer) use slice::Field;
pub use slice::Slice;
pub use turn::Turn;

#[derive(Debug)]
pub enum Open {}

#[derive(Debug)]
pub struct Paid<P>(marker::PhantomData<P>);

pub trait Bill: Sealed {
    type Payer;
}

impl Sealed for Open {}

impl<P: resident::Payer> Sealed for Paid<P> {}

impl Bill for Open {
    type Payer = Open;
}

impl<P: resident::Payer> Bill for Paid<P> {
    type Payer = P;
}

type Link<L> = ptr::NonNull<Entry<L>>;
struct Node<'d, L: Layout, const READY: bool> {
    entry: Link<L>,
    scope: marker::PhantomData<fn(&'d L) -> &'d L>,
}
type Empty<'d> = Node<'d, cell::Cell<u32>, false>;
type Ready<'d, L> = Node<'d, L, true>;

/// Inactive allocation; no item or charge exists outside its private scope.
#[repr(transparent)]
pub struct Arena<T, C = (), M: Mode<T> = cell::Cell<u32>> {
    pub(super) entries: provided::Inactive<C, Policy<T, M>, Slot<T, M>, M::Extent>,
}

type Shape<T, M> = <M as Mode<T>>::Layout;
type Policy<T, M> = sealed::State<Shape<T, M>, <M as Mode<T>>::Free<Entry<Shape<T, M>>>>;
type Slot<T, M = cell::Cell<u32>> = sealed::Slot<Shape<T, M>, T>;
type Inactive<T, C, M> = sealed::Header<C, MaybeUninit<Policy<T, M>>>;

pub struct Scope<'d, T: 'd> {
    scope: marker::PhantomData<fn(&'d ()) -> &'d ()>,
    slots: Iter<'d, Slot<T>>,
}

/// All slots are occupied or awaiting return to this arena's free list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Full {
    pub capacity: NonZeroU32,
}

pub struct Allocation<T, C, M: Mode<T>> {
    memory: tail::raw::Uninit<Inactive<T, C, M>, Slot<T, M>, M::Extent>,
}

impl<T, C, M: Mode<T>> Arena<T, C, M> {
    /// Allocates the exact arena before its context is constructed.
    pub fn try_allocate(entries: M::Extent) -> Result<Allocation<T, C, M>, alloc::Error> {
        Ok(Allocation {
            memory: tail::Plan::try_new(entries)?.try_allocate()?,
        })
    }

    pub fn context(&self) -> &C {
        &tail::raw::View::new(&self.entries).header().context
    }
    pub fn capacity(&self) -> NonZeroU32 {
        self.entries.extent().into()
    }

    pub(super) fn prepare(
        &mut self,
        limit: u32,
        resident: <M::Layout as Layout>::Shared,
    ) -> Root<'_, T, C, M>
    where
        M::Free<Entry<M::Layout>>: sealed::Chain<M::Layout>,
    {
        Root {
            view: sealed::State::activate::<C, T, M>(&mut self.entries, resident, limit),
            slots: marker::PhantomData,
        }
    }
}

impl<T, C, M: Mode<T>> Allocation<T, C, M> {
    pub fn initialize(self, context: C) -> Arena<T, C, M> {
        Arena {
            entries: self.memory.init(sealed::Header {
                state: MaybeUninit::uninit(),
                context,
            }),
        }
    }
}

const _: () = {
    assert!(!needs_drop::<State>());
    assert!(size_of::<Arena<()>>() == size_of::<usize>());
    assert!(size_of::<Root<'_, ()>>() == size_of::<usize>());
};

/// Borrowed access to the exact active header and slot layout.
#[repr(transparent)]
pub struct Root<'d, T, C = (), M: Mode<T> = cell::Cell<u32>> {
    pub(super) view: provided::Active<'d, C, Policy<T, M>, Slot<T, M>, M::Extent>,
    slots: SlotDomain<'d, T, M>,
}

impl<'d, T, C, M: Mode<T>> Root<'d, T, C, M> {
    pub fn context(&self) -> &'d C {
        &self.view.header().context
    }
    pub fn capacity(&self) -> NonZeroU32 {
        self.view.len_proof().extent().into()
    }
    pub fn has_returned(&self) -> bool {
        self.view.header().state.domain.returned.has_items()
    }
}

impl<T, C, M: Mode<T>> Clone for Root<'_, T, C, M> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T, C, M: Mode<T>> Copy for Root<'_, T, C, M> {}

type State = Policy<(), cell::Cell<u32>>;

type SlotDomain<'d, T, L> = marker::PhantomData<fn(&'d Slot<T, L>) -> &'d Slot<T, L>>;

pub struct Vacant<'d, T: 'd> {
    slot: &'d Slot<T>,
}

const _: () = {
    assert!(offset_of!(Slot<u64>, item) == size_of::<Entry>());
    assert!(size_of::<Vacant<'_, ()>>() == size_of::<usize>());
};

/// A live edge retains the slot and its paying budget.
#[derive(Debug)]
#[repr(transparent)]
pub struct Registration<'d, L: Layout = cell::Cell<u32>> {
    count: mem::raw::Count,
    scope: marker::PhantomData<fn(&'d L) -> &'d L>,
}

impl<L: Layout> buffer::Residency for Option<mem::raw::Owner<Registration<'_, L>>> {
    fn resident(&self) -> usize {
        self.as_ref().map_or(0, Registration::resident)
    }
}

impl<'d, T> Iterator for Scope<'d, T> {
    type Item = slot::Occupied<'d, T>;

    fn next(&mut self) -> Option<Self::Item> {
        let slot = self.slots.find(|slot| slot.entry.is_issued())?;
        unsafe { slot.entry.refund_live() };
        // SAFETY: this ended generation owns the initialized item until its release.
        Some(unsafe { slot.occupied() })
    }
}

impl<T, C> Arena<T, C> {
    /// # Safety
    /// End every issued access, then fully consume the returned scope while budgets remain live.
    pub unsafe fn enter_scope(&mut self) -> (Root<'_, T, C>, Scope<'_, T>) {
        let root = self.prepare(self.capacity().get(), ());
        let scope = Scope {
            slots: root.view.as_slice().iter(),
            scope: marker::PhantomData,
        };
        (root, scope)
    }
}

impl<'d, T, C> Root<'d, T, C> {
    pub fn vacant(&self) -> Option<Vacant<'d, T>> {
        let state = &self.view.header().state;
        let entry = state.free.get()?;
        // SAFETY: the free head is the complete slot from this typed arena.
        let slot = unsafe { entry.cast::<Slot<T>>().as_ref() };
        // SAFETY: a free slot contains its original free successor.
        state
            .free
            .set(unsafe { slot.entry.data.get().assume_init().free });
        Some(Vacant { slot })
    }
    pub fn pop_returned(&self) -> Option<T> {
        let state = &self.view.header().state;
        let head = state.domain.returned.pop()?;
        // SAFETY: this domain contains only complete slots of this arena.
        let slot = unsafe { head.cast::<Slot<T>>().as_ref() };
        // SAFETY: the detached slot owns its item after every external and account edge ended.
        let value = unsafe { slot.occupied() }.into_inner();
        Empty {
            entry: head,
            scope: marker::PhantomData,
        }
        .free(state);
        Some(value)
    }
}

impl Empty<'_> {
    fn free(self, state: &State) {
        use sealed::Chain as _;
        // SAFETY: this affine vacancy retains its exact detached slot.
        unsafe { self.entry.as_ref() }
            .data
            .set(state.free.link(self.entry));
    }
}

impl<T> Drop for Vacant<'_, T> {
    fn drop(&mut self) {
        // SAFETY: this typed vacancy originates in the owning item arena.
        let state = unsafe { self.slot.entry.domain.cast::<State>().as_ref() };
        Empty {
            entry: ptr::NonNull::from(self.slot).cast(),
            scope: marker::PhantomData,
        }
        .free(state);
    }
}

impl<'d, T: AsMut<[u8]>> Vacant<'d, T> {
    pub fn try_insert(
        self,
        item: T,
        resident: u32,
    ) -> Result<Loan<'d>, Rejected<T, view::LengthError>> {
        let slot = self.slot;
        // SAFETY: this vacancy exclusively owns the detached slot throughout projection.
        let item = unsafe { (*slot.item.get()).write(item) };
        let bytes = item.as_mut();
        let len = bytes.len();
        if len > resident as usize {
            let item = unsafe { (*slot.item.get()).assume_init_read() };
            return Err(Rejected::new(item, view::LengthError::new(len, resident)));
        }
        slot.entry.resident.set(MaybeUninit::new(resident));
        forget(self);
        // SAFETY: consuming this initialized vacancy transfers its sole external edge.
        Ok(unsafe { Slice::publish(slot, bytes) })
    }
}

impl<'d, L: Layout> Registration<'d, L> {
    pub(in crate::buffer) fn resident(owner: &mem::raw::Owner<Self>) -> usize {
        // SAFETY: this live owner retains the original entry and its admitted resident ceiling.
        unsafe { owner.as_ptr().cast::<Entry<L>>().as_ref().capacity() as usize }
    }
}

// SAFETY: every account edge retains this exact slot and embedded count.
unsafe impl<L: Layout> mem::raw::Edge for Registration<'_, L> {
    fn count(&self) -> &mem::raw::Count {
        &self.count
    }
}

// SAFETY: account edges retain the initialized debit; its finalizer owns both
// refunds before returning the slot, without callbacks or premature reuse.
unsafe impl<L: Layout> mem::raw::Target for Registration<'_, L> {
    unsafe fn destroy(pointer: ptr::NonNull<Self>) {
        // SAFETY: activation issued this pointer from the complete repr(C) entry.
        let pointer = pointer.cast::<Entry<L>>();
        // SAFETY: the last counted edge ended and set this registration's count to zero.
        let entry = unsafe { pointer.as_ref() };
        let domain = unsafe { entry.domain.as_ref() };
        domain.accounted.set(domain.accounted.get() - 1);
        // SAFETY: this last live edge owns the registration's remaining debit.
        unsafe { entry.refund() };
        if matches!(entry.state.get(), Phase::ReturnOnLastAccount) {
            domain.returned.finish(Ready {
                entry: pointer,
                scope: marker::PhantomData,
            });
        }
    }
}
