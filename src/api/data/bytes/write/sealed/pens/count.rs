use crate::{
    data::bytes::write,
    proof::{decimal, width},
};
use std::convert;

pub(in crate::data::bytes::write) struct Count<const SURE: bool>(usize);

impl<const SURE: bool> Count<SURE> {
    pub(in crate::data::bytes::write) fn of(source: &(impl write::Phrase + ?Sized)) -> usize {
        let mut count = Self(0);
        let Ok(()) = source.stream(&mut count);
        count.0
    }

    const fn add(&mut self, more: usize) {
        self.0 = if SURE {
            self.0.saturating_add(more)
        } else {
            self.0.wrapping_add(more)
        };
    }
}

impl<const SURE: bool> write::Stream for Count<SURE> {
    type Error = convert::Infallible;

    fn append(&mut self, source: &[u8]) -> Result<(), Self::Error> {
        self.add(source.len());
        Ok(())
    }

    fn number<T: width::Bitwidth>(
        &mut self,
        value: &decimal::Printer<T>,
    ) -> Result<(), Self::Error> {
        self.add(value.width().get());
        Ok(())
    }
}
