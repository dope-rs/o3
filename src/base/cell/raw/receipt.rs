use std::{
    cell::{Cell, UnsafeCell},
    mem::ManuallyDrop,
    num::NonZero,
    task::Poll,
};

use crate::base::{
    marker::ThreadBound,
    num::{Generation, Step},
};

pub(crate) struct Receipt<G: Step, C, W: Copy, O> {
    phase: Cell<super::Phase<G>>,
    value: UnsafeCell<Value<C, W, O>>,
    _thread: ThreadBound,
}

union Value<C, W, O> {
    vacant: (),
    pending: ManuallyDrop<(C, Option<W>)>,
    settled: ManuallyDrop<O>,
}

pub(crate) struct Reservation<'a, G: Step, C, W: Copy, O>(&'a Receipt<G, C, W, O>);

pub(crate) struct Lease<'a, G: Step, C, W: Copy, O>(&'a Receipt<G, C, W, O>);

impl<G: Step, C, W: Copy, O> Default for Receipt<G, C, W, O> {
    fn default() -> Self {
        Self {
            phase: Cell::new(super::Phase::Vacant),
            value: UnsafeCell::new(Value { vacant: () }),
            _thread: ThreadBound::NEW,
        }
    }
}

impl<G: Step, C, W: Copy, O> Receipt<G, C, W, O> {
    pub(crate) unsafe fn reserve(&self) -> Reservation<'_, G, C, W, O> {
        self.phase.set(super::Phase::Reserved);
        Reservation(self)
    }

    pub(crate) fn try_settle(
        &self,
        epoch: G,
        outcome: O,
    ) -> Result<(C, Option<W>), (super::Phase<G>, O)> {
        let phase = self.phase.get();
        if !matches!(phase, super::Phase::Pending(current) if current == epoch) {
            return Err((phase, outcome));
        }
        let ptr = self.value.get();
        let prior = unsafe {
            let prior = ManuallyDrop::take(&mut (*ptr).pending);
            (&raw mut (*ptr).settled).write(ManuallyDrop::new(outcome));
            prior
        };
        self.phase.set(super::Phase::Settled(epoch));
        Ok(prior)
    }

    unsafe fn outcome(&self) -> O {
        unsafe { ManuallyDrop::take(&mut (*self.value.get()).settled) }
    }

    unsafe fn discard(&self, prior: super::Phase<G>) {
        let ptr = self.value.get();
        match prior {
            super::Phase::Pending(_) => unsafe { ManuallyDrop::drop(&mut (*ptr).pending) },
            super::Phase::Settled(_) => unsafe { ManuallyDrop::drop(&mut (*ptr).settled) },
            super::Phase::Vacant | super::Phase::Reserved => {}
        }
    }
}

impl<G: Step, C, W: Copy, O> Drop for Receipt<G, C, W, O> {
    fn drop(&mut self) {
        let prior = self.phase.replace(super::Phase::Vacant);
        unsafe { self.discard(prior) }
    }
}

impl<'a, G: Step, C, W: Copy, O> Reservation<'a, G, C, W, O> {
    pub(crate) fn publish(self, epoch: G, context: C, wake: Option<W>) -> Lease<'a, G, C, W, O> {
        let slot = ManuallyDrop::new(self).0;
        unsafe { (&raw mut (*slot.value.get()).pending).write(ManuallyDrop::new((context, wake))) };
        slot.phase.set(super::Phase::Pending(epoch));
        Lease(slot)
    }
}

impl<G: Step, C, W: Copy, O> Drop for Reservation<'_, G, C, W, O> {
    fn drop(&mut self) {
        self.0.phase.set(super::Phase::Vacant);
    }
}

impl<G: Step, C, W: Copy, O> Lease<'_, G, C, W, O> {
    pub(crate) fn poll(&mut self, wake: W) -> Poll<O> {
        let slot = self.0;
        match slot.phase.get() {
            super::Phase::Pending(_) => {
                unsafe { (&mut (*slot.value.get()).pending).1 = Some(wake) };
                Poll::Pending
            }
            super::Phase::Settled(_) => {
                slot.phase.set(super::Phase::Vacant);
                Poll::Ready(unsafe { slot.outcome() })
            }
            super::Phase::Vacant | super::Phase::Reserved => Poll::Pending,
        }
    }

    pub(crate) fn cancel(self) -> Option<O> {
        let prior = self.0.phase.replace(super::Phase::Vacant);
        if let super::Phase::Settled(_) = prior {
            return Some(unsafe { self.0.outcome() });
        }
        unsafe { self.0.discard(prior) };
        None
    }

    pub(crate) fn discard(self) {
        let prior = self.0.phase.replace(super::Phase::Vacant);
        unsafe { self.0.discard(prior) }
    }
}

const _: () = {
    type Wake = (NonZero<usize>, usize);
    const SIZE: usize = size_of::<super::Phase<Generation>>() + size_of::<Wake>();
    assert!(size_of::<Receipt<Generation, (), Wake, ()>>() == SIZE);
    assert!(size_of::<Receipt<Generation, u64, Wake, u64>>() == SIZE + size_of::<u64>());
    assert!(size_of::<Reservation<'_, Generation, (), Wake, ()>>() == size_of::<usize>());
    assert!(size_of::<Lease<'_, Generation, (), Wake, ()>>() == size_of::<usize>());
};
