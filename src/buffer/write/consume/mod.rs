use crate::buffer::{self, bytes::scope::Range};

mod error;

pub mod scope;

pub use error::Error;

/// Validates and consumes at the actual storage owner.
pub trait Consume {
    fn remaining(&self) -> usize;
    fn try_consume(&mut self, amount: usize) -> Result<(), Error>;
    fn consume_max(&mut self, max: usize) -> usize;
}

impl<S: buffer::raw::Store> Consume for S {
    fn remaining(&self) -> usize {
        self.as_ref().len()
    }

    fn try_consume(&mut self, amount: usize) -> Result<(), Error> {
        let end = self.as_ref().len();
        Error::check(amount, end)?;
        // SAFETY: admission bounds this suffix within the retained exclusive source.
        S::project(unsafe { buffer::raw::Input::from_parts(self, amount..end) });
        Ok(())
    }

    fn consume_max(&mut self, max: usize) -> usize {
        Range::select_max::<true, _>(self, max)
    }
}
