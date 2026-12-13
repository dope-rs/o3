use std::{mem::take, num::NonZero};

use crate::{
    base::{Zero, num::bounded},
    buffer::{
        bytes::bounded::{MAX, Value},
        write::{self, SpareExt as _, Staged},
    },
};

pub struct Batch<'a, M = ()> {
    pub(super) stage: Staged<'a>,
    pub(super) meta: M,
    end: u32,
}

impl<'a> Batch<'a> {
    pub fn new(out: &'a mut Vec<u8>, limit: bounded::raw::U32<0, { MAX as u32 }>) -> Self {
        let end = bounded::raw::U32::prefix(out.capacity(), limit);
        Self::from_parts(out, end.get(), ())
    }

    pub fn finish(self) -> Value<Vec<u8>> {
        Value(self.into_parts().0)
    }
}

impl<'a, M> Batch<'a, M> {
    pub(super) fn from_parts(out: &'a mut Vec<u8>, end: u32, meta: M) -> Self {
        out.clear();
        Self {
            end,
            meta,
            stage: Staged {
                out,
                len: 0,
                capacity: 0,
            },
        }
    }

    pub(super) fn into_parts(self) -> (Vec<u8>, M) {
        (take(self.stage.out), self.meta)
    }

    pub fn reserve(&mut self, width: u16) -> usize {
        let room = self.end - self.stage.out.len() as u32;
        self.stage.capacity = u32::from(width).min(room);
        self.stage.len = 0;
        self.stage.capacity()
    }

    pub fn capacity(&self) -> usize {
        self.stage.capacity()
    }

    pub fn spare(&mut self) -> write::raw::Spare<'_> {
        self.stage.spare()
    }

    pub fn try_publish(&mut self) -> Result<NonZero<u16>, Zero> {
        let used = NonZero::new(self.stage.len as u16).ok_or(Zero)?;
        Staged {
            out: self.stage.out,
            len: take(&mut self.stage.len),
            capacity: take(&mut self.stage.capacity),
        }
        .commit();
        Ok(used)
    }
}
