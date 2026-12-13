use std::{mem::size_of, ops::ControlFlow};

mod sealed;

pub(in crate::buffer) use sealed::bytes::Split;
pub use sealed::{
    bytes::Bytes,
    fill::Fill,
    prefix::Prefix,
    record::{Field, Record},
};

pub const CAPACITY: usize = 24;

/// Exclusive reservation that publishes its initialized region on commit.
#[must_use = "commit the reservation to publish its region"]
#[repr(C)]
pub struct Append<'a, L = u8> {
    output: &'a mut [u8],
    len: &'a mut L,
}

impl<'a, L: crate::buffer::raw::Length> Append<'a, L> {
    pub(in crate::buffer) fn fit(&mut self, amount: usize) -> ControlFlow<()> {
        let Some(prefix) = self.output.split_off_mut(..amount) else {
            return ControlFlow::Continue(());
        };
        self.output = prefix;
        ControlFlow::Break(())
    }

    /// Publishes the complete reserved region and consumes its exclusive borrow.
    pub fn commit(self) {
        *self.len = L::from_usize(self.len.into_usize() + self.output.len());
    }
}

impl<L> AsRef<[u8]> for Append<'_, L> {
    fn as_ref(&self) -> &[u8] {
        self.output
    }
}

impl<L> AsMut<[u8]> for Append<'_, L> {
    fn as_mut(&mut self) -> &mut [u8] {
        self.output
    }
}

const _: () = assert!(size_of::<Append<'static>>() == 3 * size_of::<usize>());
const _: () = assert!(size_of::<Option<Append<'static>>>() == size_of::<Append<'static>>());
