use std::{cell::Cell, marker, mem::ManuallyDrop, num};

use crate::{
    base::{cell::region, marker::ThreadBound},
    buffer::{
        self,
        bytes::bounded,
        hold,
        resident::{Any, Reuse, State},
        storage::{self, alloc},
    },
    mem::credit,
};

/// One stable resident-accounting counter reused across generative regions.
#[derive(Debug)]
#[repr(C)]
pub struct Domain {
    limit: usize,
    resident: Cell<usize>,
    thread: ThreadBound,
}

impl Default for Domain {
    fn default() -> Self {
        Self::new()
    }
}

impl crate::alloc::Blank for Domain {
    const BLANK: Self = Self::new();
}

impl Domain {
    pub const fn new() -> Self {
        Self {
            limit: 0,
            resident: Cell::new(0),
            thread: ThreadBound::NEW,
        }
    }

    /// Activates an empty counter for the exact region carried by `proof`.
    pub fn try_budget<'d, P, N>(
        &'d mut self,
        capacity: usize,
        _: region::Seed<'d, P, N>,
    ) -> Result<Budget<'d, P>, Reuse> {
        if let Some(retained) = num::NonZero::new(*self.resident.get_mut()) {
            return Err(Reuse {
                retained,
                previous: self.limit,
                requested: capacity,
            });
        }
        self.limit = capacity;
        Ok(Budget {
            core: (self, marker::PhantomData),
        })
    }

    fn try_acquire(&self, amount: num::NonZero<usize>) -> Result<(), credit::Error> {
        let current = self.resident.get();
        let spare = self.limit - current;
        if amount.get() > spare {
            return Err(credit::Error::new(amount, spare));
        }
        self.resident.set(current + amount.get());
        Ok(())
    }

    fn refund(&self, amount: usize) {
        self.resident.set(self.resident.get().wrapping_sub(amount));
    }
}

const _: () = assert!(size_of::<Domain>() == size_of::<usize>() * 2);

/// A one-word authorization naming one exact stable accounting counter.
/// Credits measure retained payload capacity, excluding allocator metadata and padding.
/// Retaining a pool slot can reserve credits without allocating another backing.
#[derive(Debug)]
pub struct Budget<'d, P = Any> {
    core: (&'d Domain, marker::PhantomData<region::Identity<'d, 0, P>>),
}

impl<P> Clone for Budget<'_, P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P> Copy for Budget<'_, P> {}

impl<'d, P> Budget<'d, P> {
    pub fn capacity(self) -> usize {
        self.core.0.limit
    }

    pub fn resident(self) -> usize {
        self.core.0.resident.get()
    }

    pub fn try_retain<S: hold::raw::Retain<'d, Payer = P> + ?Sized>(
        self,
        view: storage::NonEmpty<buffer::View<'_, S>>,
    ) -> Result<storage::NonEmpty<storage::Shared<State<'d>>>, hold::Error> {
        view.try_hold(self, true)
    }

    pub const fn any(self) -> Budget<'d> {
        Budget {
            core: (self.core.0, marker::PhantomData),
        }
    }
}

impl<'d> Budget<'d> {
    pub(in crate::buffer) const fn core(self) -> &'d Domain {
        self.core.0
    }

    pub fn try_copy(
        self,
        source: &impl bounded::Source,
    ) -> Result<storage::Shared<State<'d>>, alloc::Error<credit::Error>> {
        match crate::buffer::raw::Slices::from_source(source) {
            Some(slices) => Ok(slices.try_init(self)?.into_buf().into()),
            None => Ok(storage::Shared::<State<'d>>::new()),
        }
    }

    pub fn try_charge(self, capacity: usize) -> Result<Charge<'d>, credit::Error> {
        if let Some(amount) = num::NonZero::new(capacity) {
            self.core().try_acquire(amount)?;
        }
        Ok(Charge {
            budget: self,
            capacity,
        })
    }

    pub(in crate::buffer) unsafe fn release(self, capacity: usize) {
        self.core().refund(capacity);
    }
}

const _: () = assert!(size_of::<Budget<'static>>() == size_of::<usize>());
const _: () = assert!(size_of::<Option<Budget<'static>>>() == size_of::<Budget<'static>>());
const _: () = assert!(size_of::<Option<Budget<'static, ((), ())>>>() == size_of::<usize>());
const _: () = assert!(size_of::<Budget<'static, region::Rank<0, ()>>>() == size_of::<usize>());

/// One exact resident debit. The lifetime cannot be detached by safe code.
pub struct Charge<'d> {
    budget: Budget<'d>,
    capacity: usize,
}

impl Charge<'_> {
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn try_resize(&mut self, capacity: usize) -> Result<(), credit::Error> {
        if let Some(amount) = num::NonZero::new(capacity.saturating_sub(self.capacity)) {
            self.budget.core().try_acquire(amount)?;
            self.capacity = capacity;
        } else {
            self.truncate(capacity);
        }
        Ok(())
    }

    pub(in crate::buffer) fn truncate(&mut self, capacity: usize) {
        let capacity = capacity.min(self.capacity);
        self.budget.core().refund(self.capacity - capacity);
        self.capacity = capacity;
    }
}

impl Drop for Charge<'_> {
    fn drop(&mut self) {
        self.truncate(0);
    }
}

impl<'d> From<Charge<'d>> for Budget<'d> {
    fn from(charge: Charge<'d>) -> Self {
        ManuallyDrop::new(charge).budget
    }
}

const _: () = assert!(size_of::<Charge<'static>>() == size_of::<usize>() * 2);
const _: () = assert!(size_of::<Option<Charge<'static>>>() == size_of::<Charge<'static>>());
