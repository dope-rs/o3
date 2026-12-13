use std::{mem::ManuallyDrop, ops};

use crate::{
    depot::arena::pool,
    mem::{self, slot},
};

#[repr(transparent)]
pub struct Filled<'a, T: Unpin, M: Unpin = ()>(pool::raw::Unique<'a, mem::raw::Storage<T, M>>);

impl<'a, T: Unpin, M: Unpin> Filled<'a, T, M> {
    pub fn new(mut slot: pool::raw::Unique<'a, mem::raw::Storage<T, M>>, value: T) -> Self {
        slot.get_mut().get_mut().insert(value);
        Self(slot)
    }

    pub fn metadata(&self) -> &M {
        self.0.get().get_ref().metadata()
    }

    fn occupied(&mut self) -> slot::Occupied<'_, T, (), slot::Tagged> {
        unsafe { self.0.get_mut().get_mut().occupy() }
    }

    pub fn clear(self) -> pool::raw::Unique<'a, mem::raw::Storage<T, M>> {
        let mut this = ManuallyDrop::new(self);
        this.occupied().clear();
        unsafe { pool::raw::Unique::from_entry(this.0.entry) }
    }
}

impl<T: Unpin, M: Unpin> ops::Deref for Filled<'_, T, M> {
    type Target = T;

    fn deref(&self) -> &T {
        unsafe { self.0.get().get_ref().project() }
    }
}

impl<T: Unpin, M: Unpin> ops::DerefMut for Filled<'_, T, M> {
    fn deref_mut(&mut self) -> &mut T {
        self.occupied().into_mut()
    }
}

impl<T: Unpin, M: Unpin> Drop for Filled<'_, T, M> {
    fn drop(&mut self) {
        self.occupied().clear();
    }
}

const _: () = {
    assert!(size_of::<Filled<'_, ()>>() == size_of::<usize>());
    assert!(size_of::<Option<Filled<'_, ()>>>() == size_of::<usize>());
};
