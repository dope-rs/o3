use std::mem;

use crate::mem::sealed;

#[derive(Debug)]
#[repr(transparent)]
pub struct Selected<S, const LIVE: bool>(pub(super) S);

impl<S, const LIVE: bool> Selected<S, LIVE> {
    pub(in crate::mem) fn into_inner(self) -> S {
        self.0
    }
}

impl<'a, T> Selected<&'a Option<T>, true> {
    pub(super) fn into_ref(self) -> &'a T {
        unsafe { sealed::initialized(self.0) }
    }
}

impl<'a, T> Selected<&'a mut Option<T>, true> {
    pub(in crate::mem) fn fill(slot: &'a mut Option<T>, value: T) -> Self {
        mem::forget(slot.replace(value));
        Self(slot)
    }

    pub(in crate::mem) fn get(&self) -> &T {
        Selected(&*self.0).into_ref()
    }

    pub(in crate::mem) fn get_mut(&mut self) -> &mut T {
        Selected(&mut *self.0).into_mut()
    }

    pub(in crate::mem) fn into_mut(self) -> &'a mut T {
        unsafe { sealed::initialized_mut(self.0) }
    }
}
