use std::{cell::Cell, hint, ptr};

use o3::{
    alloc,
    mem::{self, Return},
};

pub enum Root {}
pub enum Child {}

pub struct Expanded(pub [u8; 64]);

impl TryFrom<u8> for Expanded {
    type Error = mem::Rejected<u8, u8>;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Err(mem::Rejected::new(value, 9)),
            _ => Ok(Self([value; 64])),
        }
    }
}

pub struct Sink<'a>(pub &'a Cell<Option<u8>>);

impl Return for Sink<'_> {
    type Item = u8;

    fn return_item(self, item: u8) {
        assert_eq!(self.0.replace(Some(item)), None);
    }
}

pub struct Target<'a, W: mem::raw::Word = u32> {
    refs: mem::raw::Count<W>,
    pub value: usize,
    finished: &'a Cell<Option<usize>>,
}

impl<'a, W: mem::raw::Word> Target<'a, W> {
    pub fn new(refs: mem::raw::Count<W>, value: usize, finished: &'a Cell<Option<usize>>) -> Self {
        Self {
            refs,
            value,
            finished,
        }
    }

    pub fn try_owner(
        finished: &'a Cell<Option<usize>>,
    ) -> Result<mem::raw::Owner<Self, W>, alloc::Exhausted> {
        let target = alloc::Global.try_box(Self::new(mem::raw::Count::one(), 17, finished))?;
        let target = hint::black_box(target);
        // SAFETY: the allocation transfers its one initialized counted edge.
        Ok(unsafe { mem::raw::Owner::from_raw(ptr::NonNull::from(Box::leak(target))) })
    }
}

// SAFETY: the initialized target retains its own immutable reference domain.
unsafe impl<W: mem::raw::Word> mem::raw::Edge<W> for Target<'_, W> {
    fn count(&self) -> &mem::raw::Count<W> {
        &self.refs
    }
}

// SAFETY: every admitted owner uses this exact boxed target until its last edge.
unsafe impl<W: mem::raw::Word> mem::raw::Target<W> for Target<'_, W> {
    unsafe fn destroy(pointer: ptr::NonNull<Self>) {
        // SAFETY: the terminal edge transfers the complete boxed allocation.
        let target = unsafe { Box::from_raw(pointer.as_ptr()) };
        crate::common::bump(target.finished);
    }
}
