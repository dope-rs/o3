use crate::buffer::{
    self, pool,
    write::{
        self, consume,
        measured::{Bound, Overflow, Source},
    },
};

pub struct Plan<I> {
    pub(super) source: I,
    pub(super) len: usize,
}

impl<I: Source> Plan<I> {
    pub fn try_new(source: I) -> Result<Self, Overflow> {
        Ok(Self {
            len: source.try_add(0)?,
            source,
        })
    }

    pub fn try_bind(self, pool: &pool::Pool) -> Result<Bound<'_, I>, (Self, consume::Error)> {
        match pool::Limit::try_bind(pool, self.len, ()) {
            Ok(grant) => Ok(Bound {
                grant,
                source: self.source,
            }),
            Err(((), cause)) => Err((self, cause)),
        }
    }
}

unsafe impl<I: Source> buffer::raw::Initializer for Plan<I> {
    fn len(&self) -> usize {
        self.len
    }

    unsafe fn initialize(self, out: &mut write::Output) {
        self.source.emit(unsafe { write::raw::Cursor::output(out) });
    }
}
