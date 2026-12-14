use std::num::NonZero;

use crate::buffer::{
    self, View,
    bytes::bounded::{MAX, Value},
    hold,
    resident::staging::Buf,
    storage::NonEmpty,
    write::consume::scope::Error,
};

pub struct Selected<'a, S> {
    pub(super) source: &'a mut S,
    pub(super) len: NonZero<u32>,
}

unsafe impl<P> hold::raw::Cursor for Buf<'_, P> {}

unsafe impl<T: buffer::raw::Consume> hold::raw::Cursor for Value<T> {
    fn select(&mut self) -> Result<Option<Selected<'_, Self>>, Error> {
        let len = self.as_ref().len() as u32;
        Ok(Selected::new(self, len))
    }
}

impl<'a, S: hold::raw::Cursor> Selected<'a, S> {
    pub(super) fn new(source: &'a mut S, len: u32) -> Option<Self> {
        Some(Self {
            source,
            len: NonZero::new(len)?,
        })
    }

    pub fn source(&self) -> &S {
        self.source
    }

    pub fn view(&self) -> NonEmpty<View<'_, S>> {
        unsafe { buffer::raw::Source::nonempty(View::new(self.source())) }
    }

    pub fn into_inner(self) -> &'a mut S {
        self.source
    }

    pub fn finish(self) -> Option<Self> {
        let len = self.len;
        let source = self.commit(len);
        let next = source.as_ref().len() as u32;
        Self::new(source, next)
    }

    pub fn consume_max(self, count: usize) -> Option<Self> {
        if count >= self.len.get() as usize {
            return self.finish();
        }
        let Some(used) = NonZero::new(count as u32) else {
            return Some(self);
        };
        let left = self.len.get() - used.get();
        Self::new(self.commit(used), left)
    }

    fn commit(self, used: NonZero<u32>) -> &'a mut S {
        // SAFETY: this head is still exclusively selected and used is at most its length.
        unsafe { buffer::raw::Input::from(self.source).prefix::<{ MAX as u32 }>(0, used) }.commit()
    }
}
