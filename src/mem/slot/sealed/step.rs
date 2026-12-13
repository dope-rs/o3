use std::{
    marker::PhantomData,
    mem::{ManuallyDrop, forget},
    ops::ControlFlow,
};

use crate::{
    base::cell::region::Identity,
    mem::slot::{self, Occupied},
};

pub struct Resume<'s, const LIVE: bool>(PhantomData<Identity<'s>>);

#[repr(transparent)]
pub struct Step<'s, T>(Occupied<'s, T>, Resume<'s, true>);

impl<'s, T> Step<'s, T> {
    pub fn run<R>(
        owner: Occupied<'s, T>,
        run: impl for<'next> FnOnce(Step<'next, T>) -> ControlFlow<R, Resume<'next, true>>,
    ) -> ControlFlow<R, Occupied<'s, T>> {
        let bound = owner.bound;
        let mut owner = ManuallyDrop::new(owner);
        let grant = Occupied::live(slot::raw::Guard::new(owner.get_mut()), bound);
        run(Step(grant, Resume(PhantomData)))?;
        ControlFlow::Continue(ManuallyDrop::into_inner(owner))
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.0.get_mut()
    }

    pub fn resume(self) -> Resume<'s, true> {
        forget(self.0);
        self.1
    }

    pub fn take(self) -> (Occupied<'s, T>, Resume<'s, false>) {
        (self.0, Resume(PhantomData))
    }
}

const _: () = {
    assert!(size_of::<Step<'_, ()>>() == size_of::<usize>());
    assert!(size_of::<Resume<'_, true>>() == 0);
    assert!(size_of::<Resume<'_, false>>() == 0);
};
