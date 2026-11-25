use std::{mem, ptr};

use crate::depot::{
    arena::linked::{fifo, slots},
    raw::{self, Exact as _},
};

/// Capacity held for one unchanged, owned input operation.
pub(crate) struct Input<'a, T, S: raw::Input<T>> {
    store: &'a slots::Store<T>,
    source: S,
}

impl<'a, T, S: raw::Input<T>> Input<'a, T, S> {
    pub(crate) fn try_new(store: &'a slots::Store<T>, source: S) -> Result<Self, S::Error> {
        let count = source.count();
        if let Err(error) = store.check(count) {
            return Err(source.reject(error));
        }
        store.debit(count);
        Ok(Self { store, source })
    }

    fn into_parts(self) -> (&'a slots::Store<T>, S) {
        let input = mem::ManuallyDrop::new(self);
        // SAFETY: startup transfers the sole source and its reservation together.
        (input.store, unsafe { ptr::read(&input.source) })
    }

    pub(crate) fn try_collect<E>(
        self,
    ) -> Result<(fifo::ends::Exclusive<slots::Index>, S::Output), E>
    where
        S: raw::Start<T, Item = Result<T, E>, Context = ()>,
    {
        let (store, source) = self.into_parts();
        let (mut items, ()) = source.start();
        let mut links = fifo::ends::Exclusive::empty();
        while let Some(item) = items.next() {
            let value = match item {
                Ok(value) => value,
                Err(error) => {
                    // The failed item and unread suffix fit the original debit.
                    store.refund(items.remaining().raw().wrapping_add(1));
                    drop(items);
                    // SAFETY: only the initialized prefix was linked in this store.
                    drop(unsafe { slots::Drain::new(store, links.head_raw()) });
                    return Err(error);
                }
            };
            // SAFETY: the new singleton and destination are disjoint in this admitted store.
            slots::Live::append_ends(unsafe {
                raw::Proof::new((slots::Live::claim(store, value), &mut links))
            });
        }
        // SAFETY: every item was linked and iteration returned None.
        Ok((links, unsafe { items.finish() }))
    }
}

impl<T, S: raw::Input<T>> Drop for Input<'_, T, S> {
    fn drop(&mut self) {
        self.store.refund(self.source.count().raw());
    }
}
