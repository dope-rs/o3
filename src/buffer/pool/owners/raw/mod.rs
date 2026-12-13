use crate::buffer::{
    self,
    pool::{self, owners},
};

mod ptr;

pub use ptr::Ptr;
pub(in crate::buffer) use ptr::Slot;
pub(in crate::buffer::pool) use ptr::{Block, Seed};

unsafe impl<L> buffer::raw::Source for pool::Span<owners::Plain<L>, pool::Owned, pool::Frozen> where
    owners::Plain<L>: buffer::raw::Backing
{
}

unsafe impl<L, M> buffer::raw::Source for pool::Cursor<L, M> where
    owners::Plain<L>: buffer::raw::Backing
{
}

unsafe impl buffer::raw::Source for pool::Span {}

unsafe impl buffer::raw::Freeze for pool::Span {
    type Output = pool::Span<owners::Plain, pool::Owned, pool::Frozen>;

    fn freeze(self) -> Self::Output {
        self.freeze()
    }
}
