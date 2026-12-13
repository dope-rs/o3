use crate::buffer::{self, write, write::Sink as _};

pub trait Parts {
    const FIXED: usize = 0;
    fn dynamic(&self, start: usize) -> Result<usize, super::Overflow> {
        Ok(start)
    }
    fn emit<'a>(&self, out: write::raw::Cursor<'a>) -> write::raw::Cursor<'a>;
}

impl Parts for () {
    fn emit<'a>(&self, out: write::raw::Cursor<'a>) -> write::raw::Cursor<'a> {
        out
    }
}

impl<T: buffer::raw::Source + ?Sized> Parts for &T {
    fn dynamic(&self, start: usize) -> Result<usize, super::Overflow> {
        super::Overflow::add(start, self.as_ref().len())
    }

    fn emit<'a>(&self, mut out: write::raw::Cursor<'a>) -> write::raw::Cursor<'a> {
        let Ok(()) = out.write_slice(self.as_ref());
        out
    }
}

impl<A: Parts, B: Parts> Parts for (A, B) {
    const FIXED: usize = A::FIXED + B::FIXED;

    fn dynamic(&self, start: usize) -> Result<usize, super::Overflow> {
        self.1.dynamic(self.0.dynamic(start)?)
    }

    fn emit<'a>(&self, out: write::raw::Cursor<'a>) -> write::raw::Cursor<'a> {
        self.1.emit(self.0.emit(out))
    }
}

impl<T: super::Source> Parts for Option<T> {
    fn dynamic(&self, start: usize) -> Result<usize, super::Overflow> {
        match self {
            Some(value) => value.try_add(start),
            None => Ok(start),
        }
    }

    fn emit<'a>(&self, out: write::raw::Cursor<'a>) -> write::raw::Cursor<'a> {
        match self {
            Some(value) => value.emit(out),
            None => out,
        }
    }
}
