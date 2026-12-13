use std::{marker::PhantomData, ptr};

use crate::base::marker::ThreadBound;

mod receipt;
mod sealed;

pub(crate) use receipt::{Lease, Receipt, Reservation};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase<G> {
    Vacant,
    Reserved,
    Pending(G),
    Settled(G),
}

pub struct Bound<'a, T> {
    value: &'a T,
    _thread: ThreadBound,
}

pub struct Name<'a> {
    ptr: *const std::ffi::c_char,
    loan: PhantomData<&'a std::ffi::CStr>,
}

pub trait Progress {
    fn progress(&self) -> std::ffi::c_int;
}

pub trait Authorize {
    fn decide(&self, action: std::ffi::c_int, args: [Name<'_>; 4]) -> std::ffi::c_int;
}

impl<'a> Name<'a> {
    pub fn get(self) -> Option<&'a std::ffi::CStr> {
        // SAFETY: Nonnull names remain readable and immutable for this call.
        (!self.ptr.is_null()).then(|| unsafe { std::ffi::CStr::from_ptr(self.ptr) })
    }
}

impl<'a, T> Bound<'a, T> {
    pub const fn new(value: &'a T) -> Self {
        Self {
            value,
            _thread: ThreadBound::NEW,
        }
    }

    pub fn context(&self) -> *mut std::ffi::c_void {
        ptr::from_ref(self.value).cast_mut().cast()
    }
}

impl<T: Progress> Bound<'_, T> {
    /// # Safety
    /// Pass this T's original context on its owning thread while T remains shared.
    pub unsafe extern "C" fn progress(context: *mut std::ffi::c_void) -> std::ffi::c_int {
        // SAFETY: The registration retains the matching shared T for this invocation.
        unsafe { sealed::shared::<T>(&context) }.progress()
    }
}

impl<T: Authorize> Bound<'_, T> {
    /// # Safety
    /// Pass this T's original context on its owning thread while T remains shared.
    /// Nonnull names must remain readable, immutable C strings throughout the call.
    pub unsafe extern "C" fn authorizer(
        context: *mut std::ffi::c_void,
        action: std::ffi::c_int,
        first: *const std::ffi::c_char,
        second: *const std::ffi::c_char,
        database: *const std::ffi::c_char,
        origin: *const std::ffi::c_char,
    ) -> std::ffi::c_int {
        let args = [first, second, database, origin];
        // SAFETY: The matching registration keeps T and all nonnull names live through decide.
        unsafe { sealed::shared::<T>(&context).decide(action, sealed::names(&args)) }
    }
}
