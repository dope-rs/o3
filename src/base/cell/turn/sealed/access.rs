use std::{
    future::Future,
    marker::PhantomData,
    mem,
    pin::Pin,
    ptr::NonNull,
    task::{Context, Poll, Waker},
};

use crate::base::{
    cell::turn::{Family, Pair, Slot, Step},
    marker::ThreadBound,
};

struct Frame<'call, 'turn: 'call, C: Family + 'turn> {
    input: &'call mut C::Input<'turn>,
    first: bool,
    loans: PhantomData<*mut (&'call (), &'turn (), C)>,
}

pub struct Publisher<'a, C: Family>(pub(in crate::base::cell::turn) &'a Pair<C>);

struct Publication<'a>(&'a Slot);

impl Drop for Publication<'_> {
    fn drop(&mut self) {
        self.0.set(None);
    }
}

impl<C: Family> Publisher<'_, C> {
    pub fn poll<'turn, F: Future>(
        &mut self,
        input: &mut C::Input<'turn>,
        future: Pin<&mut F>,
    ) -> Poll<F::Output>
    where
        C: 'turn,
    {
        let mut frame = Frame::<C> {
            input,
            first: true,
            loans: PhantomData,
        };
        let slot = &self.0.slot;
        slot.set(Some(NonNull::from(&mut frame).cast()));
        let _active = Publication(slot);
        future.poll(&mut Context::from_waker(Waker::noop()))
    }
}

pub struct Access<'id, C: Family> {
    pub(in crate::base::cell::turn) slot: NonNull<Slot>,
    pub(in crate::base::cell::turn) brand: PhantomData<*mut (&'id (), C)>,
    pub(in crate::base::cell::turn) _thread: ThreadBound,
}

impl<'id, C: Family> Access<'id, C> {
    pub(in crate::base::cell::turn) fn fresh(_: &'id mut (), slot: NonNull<Slot>) -> Self {
        Self {
            slot,
            brand: PhantomData,
            _thread: ThreadBound::NEW,
        }
    }

    pub fn step<S: Step<C>>(&mut self, step: S) -> Option<S::Output> {
        // SAFETY: The split loan fixes the slot's address. A pinned body dies before its pair.
        let slot = unsafe { self.slot.as_ref() };
        let mut frame = slot.get()?.cast::<Frame<'_, '_, C>>();
        // SAFETY: Only this step borrows the published frame. Its fixed output cannot retain either loan.
        let frame = unsafe { frame.as_mut() };
        Some(step.run(frame.input, mem::take(&mut frame.first)))
    }
}
