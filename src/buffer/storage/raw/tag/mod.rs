use crate::{buffer, mem::rc};

mod sealed;

pub use sealed::Tag;
pub(in crate::buffer) use sealed::{Complete, Init};

// SAFETY: the concrete edge retains its original allocation, ownership, and lifetime.
unsafe impl buffer::raw::Retain for Tag {
    fn try_retain(&self) -> Result<Self, rc::Error> {
        self.0.try_clone().map(Self)
    }
}
