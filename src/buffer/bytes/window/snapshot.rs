use std::num;

use crate::{
    buffer,
    buffer::{
        storage,
        write::{self, consume, consume::Consume},
    },
    mem::rc,
};

/// Growable byte accumulator bounded by `MAX_CAPACITY`.
#[derive(Default)]
pub struct Snapshot<const MAX_CAPACITY: usize> {
    pub(in crate::buffer) state: Option<buffer::raw::Window<(), MAX_CAPACITY>>,
    pub(in crate::buffer) tail: u32,
}

impl<const MAX_CAPACITY: usize> Snapshot<MAX_CAPACITY> {
    /// Creates an empty accumulator without allocating.
    pub const fn new() -> Self {
        Self {
            state: None,
            tail: 0,
        }
    }

    pub fn try_with(capacity: num::NonZero<usize>) -> Result<Self, storage::AllocError> {
        Self::try_copy(&[], capacity)
    }

    /// Copies the input into one allocation within the bounded window.
    pub fn try_copy(
        src: &[u8],
        capacity: num::NonZero<usize>,
    ) -> Result<Self, storage::AllocError> {
        buffer::raw::Window::try_copy(src, capacity)
    }

    pub fn spare(&mut self) -> write::raw::Spare<'_> {
        buffer::raw::Window::spare(self)
    }

    pub fn freeze(self) -> storage::Shared {
        buffer::raw::Window::freeze(self)
    }

    /// Transfers the visible suffix without retaining another reference.
    pub fn into_shared(self) -> Option<storage::Shared> {
        if self.is_empty() {
            return None;
        }
        Some(self.freeze())
    }

    pub fn try_snapshot(&self) -> Result<Option<storage::Shared>, rc::Error> {
        buffer::raw::Window::retain(buffer::View::new(self))
    }

    pub fn is_empty(&self) -> bool {
        self.remaining() == 0
    }

    /// Consumes the visible bytes while retaining any acquired allocation.
    pub fn clear(&mut self) {
        if let Some(state) = &self.state {
            self.tail = state.len();
        }
    }

    /// Mutably borrows the visible suffix, copying only when another owner shares it.
    pub fn try_as_mut(&mut self) -> Result<&mut [u8], storage::AllocError> {
        buffer::raw::Window::try_as_mut(self)
    }
}

impl<const MAX_CAPACITY: usize> Consume for Snapshot<MAX_CAPACITY> {
    fn remaining(&self) -> usize {
        self.state
            .as_ref()
            .map_or(0, |state| (state.len() - self.tail) as usize)
    }

    fn try_consume(&mut self, amount: usize) -> Result<(), consume::Error> {
        consume::Error::check(amount, self.remaining())?;
        self.tail += amount as u32;
        Ok(())
    }

    fn consume_max(&mut self, max: usize) -> usize {
        let amount = max.min(self.remaining());
        self.tail += amount as u32;
        amount
    }
}

impl<const MAX_CAPACITY: usize> AsRef<[u8]> for Snapshot<MAX_CAPACITY> {
    fn as_ref(&self) -> &[u8] {
        buffer::raw::Prefix::as_slice(self)
    }
}

impl<const MAX_CAPACITY: usize> buffer::Residency for Snapshot<MAX_CAPACITY> {
    fn resident(&self) -> usize {
        self.state
            .as_ref()
            .map_or(0, |state| state.capacity().get() as usize)
    }
}

impl<const MAX_CAPACITY: usize> buffer::View<'_, Snapshot<MAX_CAPACITY>> {
    /// Retains the selection or returns the canonical empty owner.
    pub fn try_retain(self) -> Result<storage::Shared, rc::Error> {
        Ok(buffer::raw::Window::retain(self)?.unwrap_or_default())
    }
}

const _: () = assert!(size_of::<Snapshot<1>>() == 3 * size_of::<usize>());

// SAFETY: Snapshot exposes its retained initialized suffix; appends and consumption
// require its exclusive borrow and cannot mutate bytes during a source loan.
unsafe impl<const MAX_CAPACITY: usize> buffer::raw::Source for Snapshot<MAX_CAPACITY> {}

impl<const MAX: usize> write::Sink for Snapshot<MAX> {
    type Error = storage::AllocError;

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        buffer::raw::Window::write(self, [bytes])
    }

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error> {
        buffer::raw::Window::write(self, slices)
    }
}
