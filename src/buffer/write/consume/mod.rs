use crate::buffer;
use std::num::NonZero;

mod error;

pub mod scope;

pub use error::Error;

/// Validates and consumes at the actual storage owner.
pub trait Consume {
    fn remaining(&self) -> usize;
    fn try_consume(&mut self, amount: usize) -> Result<(), Error>;
    fn consume_max(&mut self, max: usize) -> usize;
}

impl Consume for &[u8] {
    fn remaining(&self) -> usize {
        self.len()
    }

    fn try_consume(&mut self, amount: usize) -> Result<(), Error> {
        let len = self.len();
        *self = self
            .get(amount..len)
            .ok_or_else(|| Error::new(NonZero::<usize>::MIN.saturating_add(amount - 1), len))?;
        Ok(())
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
