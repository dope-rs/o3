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
    mem::{ManuallyDrop, MaybeUninit, needs_drop, offset_of, size_of},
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
type Empty<'d, L> = Node<'d, L, false>;
type Ready<'d, L> = Node<'d, L, true>;

/// Inactive allocation; no item or charge exists outside its private scope.
#[repr(transparent)]
pub struct Arena<T, C = (), M: Mode<T> = cell::Cell<u32>> {
    pub(super) entries: provided::Inactive<C, Policy<T, M>, Slot<T, M>, M::Extent>,
}

type Shape<T, M> = <M as Mode<T>>::Layout;
type Policy<T, M> = sealed::State<Shape<T, M>, <M as Mode<T>>::Free<Entry<Shape<T, M>>>>;
type Slot<T, M> = sealed::Slot<Shape<T, M>, T>;
type Inactive<T, C, M> = sealed::Header<C, MaybeUninit<Policy<T, M>>>;

pub struct Scope<'d, T: 'd, L: Layout> {
    scope: marker::PhantomData<fn(&'d ()) -> &'d ()>,
    slots: Iter<'d, sealed::Slot<L, T>>,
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
    assert!(!needs_drop::<State<()>>());
    assert!(size_of::<Arena<(), (), ()>>() == size_of::<usize>());
    assert!(size_of::<Root<'_, (), (), ()>>() == size_of::<usize>());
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

impl<'d, T, C> Root<'d, T, C> {
    pub fn vacant(&self) -> Option<Vacant<'d, T>> {
        self.next_free(())
    }
}

impl<'d, T, C> Root<'d, T, C, ()> {
    pub fn try_vacant(&self) -> Result<Vacant<'d, T, (), &'d C>, Full> {
        self.next_free(self.context()).ok_or(Full {
            capacity: self.capacity(),
        })
    }
}

type State<L> = sealed::State<L, cell::Cell<Option<Link<L>>>>;

impl<L: Layout> sealed::Chain<L> for cell::Cell<Option<Link<L>>> {
    fn link(&self, entry: Link<L>) -> MaybeUninit<Data<L>> {
        MaybeUninit::new(Data {
            free: self.replace(Some(entry)),
        })
    }
}

type SlotDomain<'d, T, L> = marker::PhantomData<fn(&'d Slot<T, L>) -> &'d Slot<T, L>>;

pub struct Vacant<'d, T: 'd, L: Layout = cell::Cell<u32>, C: Copy = ()> {
    slot: &'d Slot<T, L>,
    context: C,
}

const _: () = {
    assert!(offset_of!(Slot<u8, ()>, item) == size_of::<Entry<()>>());
    assert!(offset_of!(Slot<u64, cell::Cell<u32>>, item) == size_of::<Entry>());
    assert!(size_of::<Vacant<'_, ()>>() == size_of::<usize>());
    assert!(size_of::<Vacant<'_, (), (), &'_ ()>>() == 2 * size_of::<usize>());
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

impl<T, C: buffer::raw::Fixed<T>> Arena<T, C, ()> {
    /// # Safety
    /// Retain this inactive arena for one generative scope. End all native and
    /// issued access before reclaiming it, while every paying budget remains live.
    pub unsafe fn enter(&mut self, accounts: u32) -> Root<'_, T, C, ()> {
        let resident = self.context().resident();
        self.prepare(accounts, resident)
    }
}

impl<T, C, M: Mode<T, Layout = ()>> Arena<T, C, M> {
    /// # Safety
    /// Native completion ended every projection, account and root borrow from enter.
    /// Reclaim once before reentry or release, with the original paying budgets live.
    pub unsafe fn refund_ended(&mut self) {
        for slot in self.entries.as_mut_slice() {
            // SAFETY: enter initialized every entry; the terminal ended all issued access.
            drop(unsafe { Scope::reclaim(slot.assume_init_ref()) });
        }
    }
}

impl<'d, T, L: Layout> Scope<'d, T, L> {
    unsafe fn reclaim(slot: &'d sealed::Slot<L, T>) -> Option<slot::Occupied<'d, T>> {
        if !slot.entry.is_issued() {
            return None;
        }
        if !mem::raw::Edge::is_empty(&slot.entry) {
            // SAFETY: the terminal owns the remaining debit, including forgotten account edges.
            unsafe { slot.entry.refund() };
        }
        // SAFETY: this ended generation owns the initialized item until its release.
        Some(unsafe { slot.occupied() })
    }
}

impl<'d, T, L: Layout> Iterator for Scope<'d, T, L> {
    type Item = slot::Occupied<'d, T>;

    fn next(&mut self) -> Option<Self::Item> {
        self.slots.find_map(|slot| unsafe { Self::reclaim(slot) })
    }
}

impl<T, C> Arena<T, C> {
    /// # Safety
    /// End every issued access, then fully consume the returned scope while budgets remain live.
    pub unsafe fn enter_scope(&mut self) -> (Root<'_, T, C>, Scope<'_, T, cell::Cell<u32>>) {
        let root = self.prepare(self.capacity().get(), ());
        let scope = Scope {
            slots: root.view.as_slice().iter(),
            scope: marker::PhantomData,
        };
        (root, scope)
    }
}

impl<'d, T, C, L: Layout> Root<'d, T, C, L> {
    fn next_free<X: Copy>(&self, context: X) -> Option<Vacant<'d, T, L, X>> {
        let state = &self.view.header().state;
        let entry = state.free.get()?;
        // SAFETY: the free head is the complete slot from this typed arena.
        let slot = unsafe { entry.cast::<Slot<T, L>>().as_ref() };
        // SAFETY: a free slot contains its original free successor.
        state
            .free
            .set(unsafe { slot.entry.data.get().assume_init().free });
        Some(Vacant { slot, context })
    }
    pub fn pop_returned(&self) -> Option<T> {
        let state = &self.view.header().state;
        let head = state.domain.returned.pop()?;
        // SAFETY: this domain contains only complete slots of this arena.
        let slot = unsafe { head.cast::<Slot<T, L>>().as_ref() };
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

impl<L: Layout> Node<'_, L, false> {
    fn free(self, state: &State<L>) {
        use sealed::Chain as _;
        // SAFETY: this affine vacancy retains its exact detached slot.
        unsafe { self.entry.as_ref() }
            .data
            .set(state.free.link(self.entry));
    }
}

impl<T, L: Layout, C: Copy> Drop for Vacant<'_, T, L, C> {
    fn drop(&mut self) {
        // SAFETY: this typed vacancy originates in the owning item arena.
        let state = unsafe { self.slot.entry.domain.cast::<State<L>>().as_ref() };
        Empty {
            entry: ptr::NonNull::from(self.slot).cast(),
            scope: marker::PhantomData,
        }
        .free(state);
    }
}

impl<'d, T, L: Layout, C: Copy> Vacant<'d, T, L, C> {
    fn publish(self, view: buffer::raw::Projection<'d, '_>) -> Loan<'d, L> {
        let slot = ManuallyDrop::new(self).slot;
        // SAFETY: consuming this initialized vacancy transfers its sole external edge.
        unsafe { Slice::publish(slot, view.into_inner()) }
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
        let view = match buffer::raw::Limit::new(&resident).try_project(item.as_mut()) {
            Ok(view) => view,
            Err(error) => {
                let item = unsafe { (*slot.item.get()).assume_init_read() };
                return Err(Rejected::new(item, error));
            }
        };
        slot.entry.resident.set(MaybeUninit::new(resident));
        Ok(self.publish(view))
    }
}

impl<'d, T, C> Vacant<'d, T, (), &'d C> {
    /// # Safety
    /// Own this context's completed item with its initialized prefix and exact fixed layout.
    pub(in crate::buffer) unsafe fn insert_fixed(self, item: T) -> Loan<'d, ()>
    where
        C: buffer::raw::Fixed<T>,
    {
        // SAFETY: the fixed arena initialized every slot with its admitted resident ceiling.
        let resident = unsafe { self.slot.entry.capacity() };
        let limit = buffer::raw::Limit::new(&resident);
        let item = unsafe { (*self.slot.item.get()).write(item) };
        let view = unsafe { self.context.project(item, limit) };
        self.publish(view)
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
