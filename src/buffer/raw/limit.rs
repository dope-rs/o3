use std::{marker, mem};

use crate::buffer::{self, storage::provided::view::LengthError};

/// Resident byte ceiling supplied to one projection operation.
#[derive(Eq, PartialEq)]
#[repr(transparent)]
pub struct Limit<'id> {
    resident: u32,
    operation: marker::PhantomData<fn(&'id mut ()) -> &'id mut ()>,
}

impl<'id> Limit<'id> {
    pub(in crate::buffer) const fn new(resident: &'id u32) -> Self {
        Self {
            resident: *resident,
            operation: marker::PhantomData,
        }
    }

    pub const fn get(&self) -> u32 {
        self.resident
    }

    /// Projects the prefix proved by the foreign owner contract.
    /// # Safety
    /// Prove `bytes.len() <= self.get()` while retaining this exact slice and source owner.
    pub unsafe fn project<'a>(self, bytes: &'a mut [u8]) -> buffer::raw::Projection<'a, 'id> {
        buffer::raw::Projection {
            bytes,
            operation: self.operation,
        }
    }

    /// Projects one mutable item extent after checking its resident ceiling.
    pub fn try_project<'a>(
        self,
        bytes: &'a mut [u8],
    ) -> Result<buffer::raw::Projection<'a, 'id>, LengthError> {
        let len = bytes.len();
        let bound = self.get();
        if len > bound as usize {
            return Err(LengthError::new(len, bound));
        }
        Ok(unsafe { self.project(bytes) })
    }
}

const _: () = {
    assert!(mem::size_of::<Limit<'static>>() == mem::size_of::<u32>());
    assert!(
        mem::size_of::<buffer::raw::Projection<'static, 'static>>() == 2 * mem::size_of::<usize>()
    );
};
