use std::{
    cell, marker,
    mem::{MaybeUninit, size_of},
    num::NonZero,
    ops, ptr,
};

use provided::account;

use crate::{
    buffer::{
        raw::{Policy as _, Projection},
        resident, storage,
        storage::{provided, provided::arena},
    },
    mem::raw::{self, Edge},
    mem::slot,
};

/// Only admitted registrations can change this arena's outstanding count.
#[repr(transparent)]
#[derive(Default)]
pub(super) struct Counter(cell::Cell<u32>);

/// A live edge retains the slot and its paying budget.
#[derive(Debug)]
#[repr(transparent)]
pub struct Registration<'d> {
    count: raw::Count,
    scope: marker::PhantomData<fn(&'d ()) -> &'d ()>,
}

/// The hidden scope's authority to reclaim an initialized item.
#[derive(Clone, Copy)]
enum State {
    Empty,
    ReturnOnLastAccount,
    Occupied,
}

/// An account can only exist while the slot is detached from both lists.
#[derive(Clone, Copy)]
pub(super) union Data<'d> {
    pub(super) free: Option<arena::Link<'d>>,
    pub(super) returned: arena::Link<'d>,
    budget: resident::Budget<'d>,
}

#[repr(C, align(8))]
pub(in crate::buffer::storage::provided) struct Entry<'d> {
    registration: Registration<'d>,
    state: cell::Cell<State>,
    pub(super) resident: cell::Cell<MaybeUninit<usize>>,
    pub(super) data: cell::Cell<Data<'d>>,
    pub(super) domain: &'d arena::State<'d>,
}

impl<'d> provided::Account<'d> {
    pub(in crate::buffer) fn charge(&self) -> (&usize, resident::Budget<'d>) {
        // SAFETY: this live edge points at the first field of the complete entry.
        // The debit keeps its capacity initialized and the budget arm active.
        unsafe {
            let entry = self.as_ptr().cast::<Entry<'d>>().as_ref();
            (entry.capacity(), entry.data.get().budget)
        }
    }
}

impl<'d> provided::Prefix<'_, 'd, &[u8]> {
    #[inline]
    pub(in crate::buffer) fn try_account_with<A, T>(
        &self,
        budget: resident::Budget<'d>,
        admission: A,
    ) -> Result<ops::ControlFlow<A::Declined, T>, account::Cause>
    where
        A: resident::Admission,
        T: From<storage::Shared<Option<provided::Account<'d>>>>,
    {
        if self.bytes.is_empty() {
            return Ok(ops::ControlFlow::Continue(storage::Shared::new().into()));
        }
        let pointer = self.owner.entry;
        // SAFETY: the owner retains this scope's stable slot. Occupied
        // registrations remain shared; admission invokes no user callbacks.
        let entry: &'d Entry<'d> = unsafe { pointer.as_ref() };
        let registration = &entry.registration;
        if !registration.is_empty() {
            // SAFETY: the live account keeps this slot detached with its original paying budget.
            let paying = unsafe { entry.data.get().budget };
            if !ptr::eq(paying.core(), budget.core()) {
                return Err(account::Cause::Foreign);
            }
            if let ops::ControlFlow::Break(declined) = admission.check(budget, 0) {
                return Ok(ops::ControlFlow::Break(declined));
            }
            // SAFETY: the slot owner retains this proved live registration;
            // no callbacks or edge releases intervene before the increment.
            unsafe { registration.try_retain() }.map_err(account::Cause::Retain)?;
        } else {
            let domain = entry.domain;
            let count = domain.accounted.0.get();
            let limit = domain.limit;
            if count >= limit {
                return Err(account::Cause::Exhausted { count, limit });
            }
            // SAFETY: the admitted projection fits this slot's initialized ceiling,
            // and the nonempty prefix retains at least one byte of that projection.
            let resident = unsafe { NonZero::new_unchecked(*entry.capacity() as u32) };
            if let ops::ControlFlow::Break(declined) =
                admission.check(budget, resident.get() as usize)
            {
                return Ok(ops::ControlFlow::Break(declined));
            }
            budget
                .try_acquire(resident)
                .map_err(account::Cause::Budget)?;
            domain.accounted.0.set(count + 1);
            entry.data.set(Data { budget });
            // SAFETY: the detached slot owns the debit and its count is still empty.
            unsafe { registration.activate() };
        }
        // SAFETY: admission transfers one edge to the first field of this repr(C) entry.
        let owner = unsafe { provided::Account::from_raw(pointer.cast()) };
        // SAFETY: the counted edge retains the same slot as these admitted prefix bytes.
        let extent = unsafe { storage::Shared::assume(self.bytes, Some(owner)) };
        Ok(ops::ControlFlow::Continue(extent.into()))
    }
}

impl<'d> Entry<'d> {
    pub(super) fn new(
        domain: &'d arena::State<'d>,
        resident: MaybeUninit<usize>,
        free: Option<arena::Link<'d>>,
    ) -> Self {
        Self {
            registration: Registration {
                count: raw::Count::empty(),
                scope: marker::PhantomData,
            },
            state: cell::Cell::new(State::Empty),
            resident: cell::Cell::new(resident),
            data: cell::Cell::new(Data { free }),
            domain,
        }
    }

    /// # Safety
    /// Admission initialized this u32 ceiling and the slot cannot be reused during the borrow.
    pub(in crate::buffer::storage::provided) unsafe fn capacity(&self) -> &usize {
        unsafe { (&*self.resident.as_ptr()).assume_init_ref() }
    }

    /// # Safety
    /// The registration is initialized and all its issued access has ended.
    /// Consume it once before returning the slot or initializing another charge.
    unsafe fn refund(&self) {
        // SAFETY: the registration still holds its budget and the same ceiling it debited.
        unsafe { self.data.get().budget.release(*self.capacity()) };
    }

    /// # Safety
    /// The owner must retain the sole live external edge, consumed exactly once here.
    pub(super) unsafe fn release(owner: &mut provided::Owner<'d>) {
        // SAFETY: the owner retains the sole external edge to the live slot.
        let entry = unsafe { owner.entry.as_ref() };
        if entry.registration.is_empty() {
            entry.domain.finish(arena::Ready { entry: owner.entry });
        } else {
            entry.state.set(State::ReturnOnLastAccount);
        }
    }

    /// # Safety
    /// The hidden scope has ended every issued access to the complete slot.
    pub(super) unsafe fn revoke<T, L>(
        slot: &'d arena::Slot<'d, T, L>,
    ) -> Option<slot::Occupied<'d, T>> {
        let entry = &slot.entry;
        match entry.state.get() {
            State::Empty => None,
            State::ReturnOnLastAccount | State::Occupied => {
                if !entry.registration.is_empty() {
                    // SAFETY: the ended scope owns even forgotten account edges.
                    // No issued access or count operation survives reclamation;
                    // the next generation initializes this slot before reuse.
                    unsafe { entry.refund() };
                }
                // SAFETY: this ended generation owns the initialized item until its release.
                Some(unsafe { slot.occupied() })
            }
        }
    }
}

impl<T, L> arena::Slot<'_, T, L> {
    /// # Safety
    /// The caller detached this returned slot and exclusively owns its initialized item.
    pub(super) unsafe fn take_returned(&self) -> T {
        // SAFETY: the detached slot owns the item until this move.
        let value = unsafe { self.occupied() }.into_inner();
        self.entry.state.set(State::Empty);
        value
    }
}

impl<'d> arena::Ready<'d> {
    pub(super) fn publish(self, view: Projection<'d, '_>) -> provided::Unique<'d> {
        // SAFETY: publication consumes the detached initialized slot for this projection.
        unsafe { self.entry.as_ref() }.state.set(State::Occupied);
        provided::Unique::new(view, provided::Owner { entry: self.entry })
    }
}

// SAFETY: every account edge retains this exact slot and embedded count.
unsafe impl raw::Edge for Registration<'_> {
    fn count(&self) -> &raw::Count {
        &self.count
    }
}

// SAFETY: account edges retain the initialized debit; its finalizer owns both
// refunds before returning the slot, without callbacks or premature reuse.
unsafe impl<'d> raw::Target for Registration<'d> {
    unsafe fn destroy(pointer: ptr::NonNull<Self>) {
        // Activation issued the first field's address from the complete repr(C) slot.
        let pointer = pointer.cast::<Entry<'d>>();
        // SAFETY: the last counted edge ended and set this registration's count to zero.
        let entry = unsafe { pointer.as_ref() };
        let domain = entry.domain;
        domain.accounted.0.set(domain.accounted.0.get() - 1);
        // SAFETY: this last live edge owns the registration's remaining debit.
        unsafe { entry.refund() };
        if matches!(entry.state.get(), State::ReturnOnLastAccount) {
            domain.finish(arena::Ready { entry: pointer });
        }
    }
}

const _: () = {
    assert!(size_of::<Entry<'_>>() == 4 * size_of::<usize>());
    assert!(align_of::<Entry<'_>>() == 8);
};
