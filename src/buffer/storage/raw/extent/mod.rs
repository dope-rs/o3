use crate::buffer::{
    self,
    storage::{Shared, range},
    write::consume::scope,
};

mod sealed;

pub use sealed::Extent;
pub(in crate::buffer) use sealed::Prefix;

unsafe impl<O: range::End> buffer::raw::Consume for Shared<O> {
    fn consume<const MAX: u32>(prefix: buffer::raw::Input<&mut Self, scope::Prefix<MAX>>) {
        buffer::raw::Store::advance(prefix);
    }
}
