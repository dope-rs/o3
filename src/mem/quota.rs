use std::{cell::Cell, marker, num};

use crate::{
    base::marker::ThreadBound,
    mem::{self, credit, lease},
};

/// A single-threaded counter from which refundable reservations are drawn.
#[repr(transparent)]
pub struct Ledger<Tag = ()> {
    remaining: Cell<usize>,
    thread: ThreadBound,
    tag: marker::PhantomData<*mut Tag>,
}

#[repr(transparent)]
pub struct Return<'source, Tag = (), A = ()> {
    source: &'source Cell<usize>,
    tag: marker::PhantomData<*mut (Tag, A)>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Exhausted;

/// The result of conditionally admitting one item under quota.
#[must_use = "admission reports whether work was acquired or quota was exhausted"]
pub enum Admission<T> {
    Item(T),
    Empty,
    Exhausted,
}

/// An exclusive loan admitting one quota debit after acquisition succeeds.
#[must_use = "commit only after acquiring an item"]
#[repr(transparent)]
pub struct Take<'a> {
    remaining: &'a mut usize,
    thread: ThreadBound,
}

impl<'a> Take<'a> {
    pub(in crate::mem) fn new(left: &'a mut usize) -> Option<Self> {
        if *left == 0 {
            return None;
        }
        Some(Self {
            remaining: left,
            thread: ThreadBound::NEW,
        })
    }

    /// Commits the nonzero debit retained by this exclusive loan.
    pub fn commit(self) {
        *self.remaining -= 1;
    }
}

impl<Tag> Ledger<Tag> {
    pub const fn new(left: usize) -> Self {
        Self {
            remaining: Cell::new(left),
            thread: ThreadBound::NEW,
            tag: marker::PhantomData,
        }
    }

    pub fn remaining(&self) -> usize {
        self.remaining.get()
    }

    fn sink<T, A>(&self) -> Return<'_, T, A> {
        Return {
            source: &self.remaining,
            tag: marker::PhantomData,
        }
    }

    pub fn try_acquire(
        &self,
        amount: num::NonZeroUsize,
    ) -> Result<mem::Lease<Return<'_, Tag, num::NonZeroUsize>>, credit::Error> {
        self.debit(amount.get())
            .map_err(|spare| credit::Error::new(amount, spare))?;
        Ok(mem::Lease::new(self.sink(), amount))
    }

    /// Replaces the available quota after every reservation has ended.
    pub fn reset(&mut self, left: usize) {
        *self.remaining.get_mut() = left;
    }

    /// Loans one debit until the exclusive consumer acquires an item.
    pub fn admit(&mut self) -> Option<Take<'_>> {
        Take::new(self.remaining.get_mut())
    }

    pub fn take(&self) -> Result<(), Exhausted> {
        self.debit(1).map_err(|_spare| Exhausted)
    }

    fn debit(&self, amount: usize) -> Result<(), usize> {
        let spare = self.remaining();
        self.remaining.set(spare.checked_sub(amount).ok_or(spare)?);
        Ok(())
    }

    fn reserve_up(&self, limit: usize) -> usize {
        let spare = self.remaining();
        let amount = spare.min(limit);
        if amount != 0 {
            self.remaining.set(spare - amount);
        }
        amount
    }

    /// Reserves one refundable unit whose owner may consume its parts.
    pub fn open(&self) -> Option<mem::Lease<Return<'_, Tag>, lease::Open>> {
        self.take().ok()?;
        Some(mem::Lease::open(self.sink(), ()))
    }

    pub fn lease_up<T>(&self, limit: usize) -> mem::Lease<Return<'_, T, usize>> {
        mem::Lease::new(self.sink(), self.reserve_up(limit))
    }

    pub fn share_up<T>(&self, limit: usize) -> mem::Lease<Return<'_, T, Ledger<T>>> {
        mem::Lease::new(self.sink(), Ledger::new(self.reserve_up(limit)))
    }

    pub fn reserve<T>(
        &self,
        limit: num::NonZeroUsize,
        debit: bool,
    ) -> Option<mem::Lease<Return<'_, T, Ledger<T>>, mem::raw::Batch>> {
        let unused = limit.get() - 1;
        self.debit(unused + usize::from(debit)).ok()?;
        Some(mem::Lease::from_parts((self.sink(), Ledger::new(unused))))
    }
}

trait Refund {
    fn amount(&self) -> usize;
}

impl Refund for () {
    fn amount(&self) -> usize {
        1
    }
}

impl Refund for usize {
    fn amount(&self) -> usize {
        *self
    }
}

impl Refund for num::NonZeroUsize {
    fn amount(&self) -> usize {
        self.get()
    }
}

impl<Tag> Refund for Ledger<Tag> {
    fn amount(&self) -> usize {
        self.remaining.get()
    }
}

impl<Tag, A: Refund> mem::Return for Return<'_, Tag, A> {
    type Item = A;

    fn return_item(self, item: A) {
        let amount = item.amount();
        if amount != 0 {
            self.source.set(self.source.get().wrapping_add(amount));
        }
    }
}

const _: () = {
    use std::mem::{align_of, size_of};

    assert!(size_of::<Ledger>() == size_of::<usize>());
    assert!(align_of::<Ledger>() == align_of::<usize>());
    assert!(size_of::<Return<'static>>() == size_of::<usize>());
    assert!(
        size_of::<mem::Lease<Return<'static, (), num::NonZeroUsize>>>() == 2 * size_of::<usize>()
    );
    assert!(
        size_of::<Option<mem::Lease<Return<'static, (), num::NonZeroUsize>>>>()
            == 2 * size_of::<usize>()
    );
    assert!(size_of::<mem::Lease<Return<'static>>>() == size_of::<usize>());
    assert!(size_of::<Option<mem::Lease<Return<'static>>>>() == size_of::<usize>());
    assert!(size_of::<mem::Lease<Return<'static>, lease::Open>>() == size_of::<usize>());
    assert!(size_of::<Option<mem::Lease<Return<'static>, lease::Open>>>() == size_of::<usize>());
    assert!(size_of::<mem::Lease<Return<'_, (), Ledger>>>() == 2 * size_of::<usize>());
    assert!(
        size_of::<mem::Lease<Return<'_, (), Ledger>, mem::raw::Batch>>() == 2 * size_of::<usize>()
    );
    assert!(size_of::<mem::Lease<Return<'_, (), usize>>>() == 2 * size_of::<usize>());
    assert!(size_of::<Admission<usize>>() == 2 * size_of::<usize>());
    let _: [(); size_of::<Option<Take<'_>>>()] = [(); size_of::<usize>()];
};
