use std::mem::MaybeUninit;

use crate::{base::marker::ThreadBound, mem::slot::Occupied};

/// Exclusive initialization authority; the backing has no value destructor.
#[derive(Debug)]
#[repr(transparent)]
pub struct Vacant<'a, T> {
    pub(super) value: &'a mut MaybeUninit<T>,
    bound: ThreadBound,
}

impl<'a, T> Vacant<'a, T> {
    pub fn new(value: &'a mut MaybeUninit<T>) -> Self {
        Self {
            value,
            bound: ThreadBound::NEW,
        }
    }

    pub fn get_mut(&mut self) -> &mut MaybeUninit<T> {
        self.value
    }

    /// # Safety
    /// This slot contains one valid, exclusively owned T with no prior pinning obligation.
    pub unsafe fn assume_init(self) -> Occupied<'a, T> {
        Occupied {
            value: unsafe { self.value.assume_init_mut() },
            bound: self.bound,
        }
    }

    pub fn insert(self, value: T) -> Occupied<'a, T> {
        Occupied {
            value: self.value.write(value),
            bound: self.bound,
        }
    }
}

const _: () = {
    assert!(size_of::<Vacant<'_, ()>>() == size_of::<usize>());
    assert!(size_of::<Option<Vacant<'_, ()>>>() == size_of::<usize>());
};
