use std::{num::NonZero, ops::ControlFlow};

use crate::buffer::{
    self, View,
    bytes::bounded::{MAX, Value},
    storage::NonEmpty,
    write::consume::scope::Error,
};

pub struct Selected<'a, S> {
    source: &'a mut S,
    len: NonZero<u32>,
}

impl<'a, T: buffer::raw::Consume> Selected<'a, Value<T>> {
    pub fn bounded(source: &'a mut Value<T>) -> Option<Self> {
        let len = source.as_ref().len() as u32;
        Self::new(source, len)
    }
}

impl<'a, S: buffer::raw::Consume> Selected<'a, S> {
    pub(super) fn new(source: &'a mut S, len: u32) -> Option<Self> {
        Some(Self {
            source,
            len: NonZero::new(len)?,
        })
    }

    pub fn try_new(source: &'a mut S) -> Result<Option<Self>, Error> {
        let len = source.as_ref().len();
        if len > MAX {
            return Err(Error::Maximum {
                count: unsafe { NonZero::new_unchecked(len) },
                maximum: MAX as u32,
            });
        }
        Ok(Self::new(source, len as u32))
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

    pub fn consume_max(self, count: usize) -> ControlFlow<&'a mut S, Self> {
        if count >= self.len.get() as usize {
            return ControlFlow::Break(self.source);
        }
        let Some(used) = NonZero::new(count as u32) else {
            return ControlFlow::Continue(self);
        };
        let prefix =
            unsafe { buffer::raw::Input::from(self.source).prefix::<{ MAX as u32 }>(0, used) };
        ControlFlow::Continue(Self {
            source: prefix.commit(),
            len: unsafe { NonZero::new_unchecked(self.len.get() - used.get()) },
        })
    }
}
