use std::{cell, num};

use crate::{
    base::marker::ThreadBound,
    mem::{credit, quota},
};

#[derive(Debug)]
#[repr(C)]
pub(crate) struct Account<L = ()> {
    limit: L,
    value: cell::Cell<usize>,
    thread: ThreadBound,
}

impl<L> Account<L> {
    const fn with(value: usize, limit: L) -> Self {
        Self {
            limit,
            value: cell::Cell::new(value),
            thread: ThreadBound::NEW,
        }
    }

    pub(crate) fn get(&self) -> usize {
        self.value.get()
    }
}

impl Account<usize> {
    pub(crate) const fn held(limit: usize) -> Self {
        Self::with(0, limit)
    }

    pub(crate) const fn limit(&self) -> usize {
        self.limit
    }

    /// Commits admission before the owner can invoke reentrant work.
    pub(crate) fn try_acquire(&self, amount: num::NonZero<usize>) -> Result<(), credit::Error> {
        let current = self.get();
        let spare = self.limit - current;
        if amount.get() > spare {
            return Err(credit::Error::new(amount, spare));
        }
        self.value.set(current + amount.get());
        Ok(())
    }

    /// The private owner consumes this exact account's outstanding debit.
    pub(crate) fn refund(&self, amount: usize) {
        self.value.set(self.get().wrapping_sub(amount));
    }
}

impl Account {
    pub(in crate::mem) const fn new(left: usize) -> Self {
        Self::with(left, ())
    }

    pub(crate) fn try_acquire(&self, amount: num::NonZero<usize>) -> Result<(), credit::Error> {
        let spare = self.value.get();
        if amount.get() > spare {
            return Err(credit::Error::new(amount, spare));
        }
        self.value.set(spare - amount.get());
        Ok(())
    }

    pub(crate) fn reserve(&self, amount: usize) -> Result<(), quota::Exhausted> {
        let left = self
            .value
            .get()
            .checked_sub(amount)
            .ok_or(quota::Exhausted)?;
        self.value.set(left);
        Ok(())
    }

    pub(crate) fn reserve_up(&self, limit: usize) -> usize {
        let spare = self.value.get();
        let amount = spare.min(limit);
        if amount != 0 {
            self.value.set(spare - amount);
        }
        amount
    }

    pub(in crate::mem) fn refund_spare(&self, amount: usize) {
        if amount != 0 {
            self.value.set(self.get().wrapping_add(amount));
        }
    }
}

const _: () = assert!(size_of::<Account>() == size_of::<usize>());
const _: () = assert!(size_of::<Account<usize>>() == 2 * size_of::<usize>());
