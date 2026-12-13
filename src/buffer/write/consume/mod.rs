use crate::buffer;

mod error;
mod sealed;

pub mod scope;

pub use error::Error;
pub use sealed::rewrite::Rewrite;
pub use sealed::series::{Replay, Run, Series, Stored};

/// Validates and consumes at the actual storage owner.
pub trait Consume {
    fn remaining(&self) -> usize;
    fn consume_max(&mut self, max: usize) -> usize;

    fn try_consume(&mut self, amount: usize) -> Result<(), Error> {
        Error::check(amount, self.remaining())?;
        self.consume_max(amount);
        Ok(())
    }
}

impl Consume for &[u8] {
    fn remaining(&self) -> usize {
        self.len()
    }

    fn consume_max(&mut self, max: usize) -> usize {
        let used = self.len().min(max);
        *self = &self[used..];
        used
    }
}

impl<S: buffer::raw::Store> Consume for S {
    fn remaining(&self) -> usize {
        self.as_ref().len()
    }

    fn try_consume(&mut self, amount: usize) -> Result<(), Error> {
        let tail = buffer::raw::Input::from(self).try_tail(amount)?;
        buffer::raw::select::<true, _>(tail);
        Ok(())
    }

    fn consume_max(&mut self, max: usize) -> usize {
        buffer::raw::select_max::<true, _>(self, max)
    }
}
