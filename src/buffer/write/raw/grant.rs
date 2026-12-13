use std::ptr::NonNull;

use crate::{
    alloc,
    buffer::{bytes::bounded::Value, write::Commit},
};

pub struct Grant<T = Value<Vec<u8>>> {
    bytes: T,
    limit: u16,
}

impl Grant {
    pub fn try_new(mut bytes: Vec<u8>, limit: u16) -> Result<Self, (Vec<u8>, alloc::Error)> {
        bytes.clear();
        if let Err(error) = alloc::Global.try_grow(&mut bytes, usize::from(limit)) {
            return Err((bytes, error));
        }
        Ok(Self {
            bytes: Value(bytes),
            limit,
        })
    }

    pub(in crate::buffer) fn remaining(&self) -> u32 {
        u32::from(self.limit) - self.bytes.0.len() as u32
    }

    pub fn spare(&mut self) -> super::Spare<'_, 0, Value<Vec<u8>>> {
        let room = self.remaining();
        let pointer = NonNull::from(self.bytes.0.spare_capacity_mut()).cast();
        super::Spare::new(pointer, &mut self.bytes, room, 0)
    }

    pub fn into_inner(self) -> Value<Vec<u8>> {
        self.bytes
    }
}

impl AsRef<[u8]> for Grant {
    fn as_ref(&self) -> &[u8] {
        self.bytes.as_ref()
    }
}

impl<'a> Grant<[&'a [u8]; 2]> {
    pub fn pair<const A: usize, const B: usize>(
        first: Value<&'a [u8], A>,
        second: Value<&'a [u8], B>,
    ) -> Self {
        const { assert!(A + B <= u16::MAX as usize) };
        Self {
            limit: (first.0.len() + second.0.len()) as u16,
            bytes: [first.0, second.0],
        }
    }

    pub fn width(&self) -> usize {
        usize::from(self.limit)
    }

    pub fn try_write(self, bytes: Vec<u8>) -> Result<Value<Vec<u8>>, (Vec<u8>, alloc::Error)> {
        let mut grant = Grant::try_new(bytes, self.limit)?;
        let mut out = grant.spare();
        unsafe {
            super::publish(
                (&mut out.len, out.pointer.as_ptr().cast()),
                &self.bytes,
                self.width(),
            );
        }
        Commit::commit(out);
        Ok(grant.into_inner())
    }
}
