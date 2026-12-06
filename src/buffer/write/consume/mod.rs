use crate::buffer;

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
        buffer::raw::Input::from(self)
            .try_tail(amount)?
            .project::<true>();
        Ok(())
    }

    fn consume_max(&mut self, max: usize) -> usize {
        buffer::raw::select_max::<true, _>(self, max)
    }
}
