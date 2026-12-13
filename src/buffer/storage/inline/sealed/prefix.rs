use std::mem::MaybeUninit;

use crate::{
    buffer::{
        bytes::{bounded, window::reserve},
        storage::sealed::range,
        write,
    },
    depot::array::Len,
};

#[repr(C)]
#[derive(Debug)]
pub struct Prefix<const N: usize, const C: usize = 0> {
    bytes: [MaybeUninit<u8>; N],
    len: u8,
    sent: [u8; C],
}

impl<const N: usize> Prefix<N> {
    pub(in crate::buffer::storage) fn assign(&mut self, value: bounded::Text<'_, N>) {
        let bytes = value.as_str().as_bytes();
        unsafe { write::raw::publish(self.parts(), bytes, bytes.len()) }
    }
}

impl<const N: usize, const C: usize> Prefix<N, C> {
    pub const fn new() -> Self {
        const { assert!(N <= u8::MAX as usize && C <= 1, "capacity") };
        Self {
            bytes: [MaybeUninit::uninit(); N],
            len: 0,
            sent: [0; C],
        }
    }

    pub fn from_parts<const H: usize, const M: usize>(
        head: [u8; H],
        tail: bounded::Value<&[u8], M>,
    ) -> Self {
        const { assert!(H <= N && M <= N - H, "capacity") };
        let mut out = Self::new();
        let tail = tail.as_slice();
        unsafe { write::raw::publish(out.parts(), &(head.as_slice(), tail), H + tail.len()) };
        out
    }

    fn parts(&mut self) -> (&mut u8, *mut u8) {
        (&mut self.len, self.bytes.as_mut_ptr().cast())
    }

    fn reset(&mut self, limit: Len<N>) -> &mut [MaybeUninit<u8>] {
        self.len = 0;
        self.sent = [0; C];
        limit.prefix_mut(&mut self.bytes)
    }

    pub fn try_write<T, E>(
        &mut self,
        limit: Len<N>,
        write: impl FnOnce(write::raw::Slice<'_, &mut usize>) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut out = write::raw::Slice::uninit(self.reset(limit));
        let result = write(out.reborrow())?;
        self.len = out.len() as u8;
        Ok(result)
    }

    pub fn try_spare<E>(
        &mut self,
        limit: Len<N>,
        write: impl FnOnce(write::raw::Spare<'_>) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut len = 0;
        write(write::raw::Spare::from_parts(self.reset(limit), &mut len))?;
        self.len = len as u8;
        Ok(())
    }

    fn suffix(bytes: &[MaybeUninit<u8>; N], len: u8, sent: [u8; C]) -> &[u8] {
        let start = sent.into_iter().map(usize::from).sum();
        unsafe { range(bytes.as_ptr().cast(), start, usize::from(len) - start) }
    }
}

impl<const B: usize> Prefix<B, 1> {
    pub(in crate::buffer) fn loan(&mut self) -> reserve::Source<'_, 1> {
        let source = Self::suffix(&self.bytes, self.len, self.sent);
        let [sent] = &mut self.sent;
        reserve::Source::new(source, sent)
    }
}

impl<const N: usize, const C: usize> Default for Prefix<N, C> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize, const C: usize> AsRef<[u8]> for Prefix<N, C> {
    fn as_ref(&self) -> &[u8] {
        Self::suffix(&self.bytes, self.len, self.sent)
    }
}
