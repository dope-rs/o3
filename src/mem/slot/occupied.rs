use std::{borrow, mem, ops, pin, ptr};

use crate::{base::marker::ThreadBound, mem::slot};

/// Owns one initialized value while exclusively borrowing its backing storage.
/// Forgetting it leaks the value; the backing never owns a second destructor.
#[derive(Debug)]
#[repr(transparent)]
pub struct Occupied<'a, T> {
    pub(super) value: &'a mut T,
    pub(super) bound: ThreadBound,
}

impl<'a, T> Occupied<'a, T> {
    pub fn get_mut(&mut self) -> &mut T {
        self.value
    }

    /// Moves out the initialized value, releasing its borrowed backing.
    pub fn into_inner(self) -> T {
        let owner = mem::ManuallyDrop::new(self);
        unsafe { ptr::read(&*owner.value) }
    }

    /// Moves out the value while retaining its exact vacant backing.
    pub fn take(self) -> (T, slot::raw::Vacant<'a, T>) {
        let vacant = self.into_uninit();
        (unsafe { vacant.value.assume_init_read() }, vacant)
    }

    /// Returns the same backing without reading or dropping the stored value.
    /// The original exclusive loan transfers after disarming its sole destructor.
    pub fn into_uninit(self) -> slot::raw::Vacant<'a, T> {
        let mut owner = mem::ManuallyDrop::new(self);
        let place = ptr::from_mut(&mut *owner.value).cast::<mem::MaybeUninit<T>>();
        slot::raw::Vacant::new(unsafe { &mut *place })
    }

    /// Pins this initialized value until the callback returns, then drops it in place.
    /// The consumed owner retains destruction even if the callback forgets its pin.
    pub fn with_pin<R>(self, run: impl for<'p> FnOnce(pin::Pin<&'p mut T>) -> R) -> R {
        run(unsafe { pin::Pin::new_unchecked(&mut *self.value) })
    }
}

impl<T> borrow::Borrow<T> for Occupied<'_, T> {
    fn borrow(&self) -> &T {
        self.value
    }
}

impl<T> borrow::BorrowMut<T> for Occupied<'_, T> {
    fn borrow_mut(&mut self) -> &mut T {
        self.value
    }
}

impl<T> ops::Deref for Occupied<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.value
    }
}

impl<T> Drop for Occupied<'_, T> {
    /// Consumes this affine owner's value once; its borrowed backing has no destructor.
    fn drop(&mut self) {
        unsafe { ptr::drop_in_place(self.value) };
    }
}
