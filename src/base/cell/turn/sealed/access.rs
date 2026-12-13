use std::{marker::PhantomData, mem, ptr::NonNull};

use crate::base::{
    cell::turn::{Family, Frame, Slot, Step},
    marker::ThreadBound,
};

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
        let frame = slot.get()?;
        Some(unsafe { run::<C, S>(frame.cast(), step) })
    }
}

unsafe fn run<'call, 'turn: 'call, C: Family + 'turn, S: Step<C>>(
    mut frame: NonNull<Frame<'call, 'turn, C>>,
    step: S,
) -> S::Output {
    // SAFETY: This step alone borrows the active frame. Only the outer reborrow
    // is shortened. The fixed output cannot retain either fresh loan.
    let frame = unsafe { frame.as_mut() };
    step.run(frame.input, mem::take(&mut frame.first))
}
