use std::{marker, mem};

use crate::mem::{Return, lease, quota};

/// Returns its item to the sink when dropped.
///
/// The default sealed mode permits observation and return, but not mutation or
/// disarming. Those operations require [`lease::Open`].
#[must_use = "dropping the lease returns its item"]
pub struct Lease<R: Return, M = lease::Sealed> {
    parts: mem::ManuallyDrop<(R, R::Item)>,
    mode: marker::PhantomData<M>,
}

impl<R: Return> Lease<R> {
    pub const fn new(sink: R, item: R::Item) -> Self {
        Self::from_parts((sink, item))
    }
}

impl<R: Return> Lease<R, lease::Open> {
    pub const fn open(sink: R, item: R::Item) -> Self {
        Self::from_parts((sink, item))
    }

    pub fn item_mut(&mut self) -> &mut R::Item {
        &mut self.parts.1
    }

    /// Mutably borrows the return contract and its unchanged item together.
    pub fn parts_mut(&mut self) -> (&mut R, &mut R::Item) {
        let (sink, item) = &mut *self.parts;
        (sink, item)
    }

    /// Disarms this lease and returns its sink and item.
    pub fn into_parts(self) -> (R, R::Item) {
        let mut this = mem::ManuallyDrop::new(self);

        // SAFETY: ManuallyDrop suppresses Lease::drop; the initialized pair
        // is moved exactly once and is not accessed afterward.
        unsafe { mem::ManuallyDrop::take(&mut this.parts) }
    }
}

impl<R: Return, M> Lease<R, M> {
    pub(in crate::mem) const fn from_parts(parts: (R, R::Item)) -> Self {
        Self {
            parts: mem::ManuallyDrop::new(parts),
            mode: marker::PhantomData,
        }
    }

    pub fn sink(&self) -> &R {
        &self.parts.0
    }

    pub fn item(&self) -> &R::Item {
        &self.parts.1
    }
}

impl<Tag> Lease<quota::Return<'_, Tag, usize>> {
    pub fn remaining(&self) -> usize {
        self.parts.1
    }

    pub fn take(&mut self) -> Option<quota::Take<'_>> {
        quota::Take::new(&mut self.parts.1)
    }
}

impl<Tag> Lease<quota::Return<'_, Tag, quota::Ledger<Tag>>, crate::mem::raw::Batch> {
    pub fn limit(&mut self, unused: usize) {
        let ledger = &mut self.parts.1;
        ledger.reset(ledger.remaining().min(unused));
    }
}

impl<R: Return, M> Drop for Lease<R, M> {
    fn drop(&mut self) {
        // SAFETY: the initialized pair is transferred once before the sink
        // consumes its item; the ManuallyDrop field has no later destruction.
        let (sink, item) = unsafe { mem::ManuallyDrop::take(&mut self.parts) };
        sink.return_item(item);
    }
}
