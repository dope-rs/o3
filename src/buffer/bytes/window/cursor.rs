use std::ops::RangeTo;

use crate::{
    buffer::{self, bytes::window::Snapshot, write::consume},
    mem::Rejected,
};

pub enum Cursor<'window, 'fresh, const N: usize> {
    Borrowed((&'window mut Snapshot<N>, &'fresh [u8])),
    Buffered(&'window mut Snapshot<N>),
}

impl<const N: usize> AsRef<[u8]> for Cursor<'_, '_, N> {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Borrowed((_, bytes)) => bytes,
            Self::Buffered(source) => source.as_ref(),
        }
    }
}

impl<const N: usize> Cursor<'_, '_, N> {
    pub fn try_prefix(
        &mut self,
        end: usize,
    ) -> Result<buffer::raw::Input<&mut Self, RangeTo<usize>>, Rejected<&mut Self, consume::Error>>
    {
        buffer::raw::Input::try_from((self, ..end))
    }
}

impl<const N: usize> consume::Consume for Cursor<'_, '_, N> {
    fn remaining(&self) -> usize {
        match self {
            Self::Borrowed((_, bytes)) => bytes.len(),
            Self::Buffered(source) => source.remaining(),
        }
    }

    fn try_consume(&mut self, amount: usize) -> Result<(), consume::Error> {
        let _: &mut Self = self.try_prefix(amount).map_err(Rejected::discard)?.into();
        Ok(())
    }

    fn consume_max(&mut self, max: usize) -> usize {
        match self {
            Self::Borrowed((_, bytes)) => bytes.consume_max(max),
            Self::Buffered(source) => source.consume_max(max),
        }
    }
}
