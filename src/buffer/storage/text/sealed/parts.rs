use std::{num::NonZero, ops::ControlFlow, slice};

use crate::{
    alloc,
    buffer::{self, write::consume},
    mem::Rejected,
};

type Part<'a> = Result<(&'a [NonZero<u8>], bool), usize>;

#[derive(Debug)]
pub struct Parts<O> {
    owner: O,
    next: usize,
}

#[derive(Debug)]
#[repr(transparent)]
pub struct Clean<O>(O);

impl<O: buffer::raw::Source> Parts<O> {
    pub fn new(owner: O) -> Self {
        Self { owner, next: 0 }
    }

    pub fn next_part(
        &mut self,
        sep: NonZero<u8>,
        stop: Option<u8>,
    ) -> ControlFlow<usize, Part<'_>> {
        let bytes = self.owner.as_ref();
        let start = self.next;
        let mut end = start;
        while let Some(&byte) = bytes.get(end) {
            if Some(byte) == stop {
                return ControlFlow::Break(end);
            }
            if byte == 0 || byte == sep.get() {
                let after = end + 1;
                if let Some(stop) = stop
                    && let Some(offset) = bytes[after..].iter().position(|&b| b == stop)
                {
                    return ControlFlow::Break(after + offset);
                }
                if byte == 0 {
                    return ControlFlow::Continue(Err(end));
                }
                break;
            }
            end += 1;
        }
        let more = end < bytes.len();
        self.next = end + usize::from(more);
        let part = unsafe { nonzero(bytes.get_unchecked(start..end)) };
        ControlFlow::Continue(Ok((part, more)))
    }

    pub fn finish(self) -> Result<Clean<O>, Self> {
        if self.next == self.owner.as_ref().len() {
            Ok(Clean(self.owner))
        } else {
            Err(self)
        }
    }
}

impl<O: buffer::raw::Source> Clean<O> {
    pub fn as_part(&self) -> &[NonZero<u8>] {
        unsafe { nonzero(self.0.as_ref()) }
    }
}

impl<'a> Clean<&'a [u8]> {
    pub fn into_part(self) -> &'a [NonZero<u8>] {
        unsafe { nonzero(self.0) }
    }
}

const unsafe fn nonzero(bytes: &[u8]) -> &[NonZero<u8>] {
    unsafe { slice::from_raw_parts(bytes.as_ptr().cast(), bytes.len()) }
}

#[derive(Clone, Copy, Debug)]
pub struct Suffix<'a>(&'a [NonZero<u8>]);

impl<'a> Suffix<'a> {
    pub const fn try_new(value: &'a [NonZero<u8>]) -> Result<Self, consume::Error> {
        if let Some(len) = NonZero::new(value.len())
            && len.get() > u8::MAX as usize
        {
            return Err(consume::Error::new(len, u8::MAX as usize));
        }
        Ok(Self(value))
    }

    pub const fn as_part(&self) -> &'a [NonZero<u8>] {
        self.0
    }

    unsafe fn write(self, target: *mut u8) {
        unsafe {
            buffer::raw::Transfer::copy_to(Terminated::bytes(self.0), target);
            target.add(self.0.len()).write(0);
        }
    }
}

#[derive(Debug)]
pub struct Terminated {
    bytes: Vec<u8>,
    suffix: u8,
}

impl Terminated {
    pub const fn try_part(bytes: &[u8]) -> Result<&[NonZero<u8>], usize> {
        let mut at = 0;
        while at < bytes.len() {
            if bytes[at] == 0 {
                return Err(at);
            }
            at += 1;
        }
        Ok(unsafe { nonzero(bytes) })
    }

    pub const fn bytes(value: &[NonZero<u8>]) -> &[u8] {
        unsafe { slice::from_raw_parts(value.as_ptr().cast(), value.len()) }
    }

    pub fn try_copy(base: &[NonZero<u8>], suffix: Suffix<'_>) -> Result<Self, alloc::Error> {
        let mut bytes = alloc::Global.try_uninit::<u8>(base.len() + suffix.0.len() + 1)?;
        let target = bytes.as_mut_ptr().cast::<u8>();
        unsafe {
            buffer::raw::Transfer::copy_to(Self::bytes(base), target);
            suffix.write(target.add(base.len()));
            Ok(Self {
                bytes: bytes.assume_init().into_vec(),
                suffix: suffix.0.len() as u8,
            })
        }
    }

    pub fn try_append(
        base: Clean<Vec<u8>>,
        suffix: Suffix<'_>,
    ) -> Result<Self, Rejected<Clean<Vec<u8>>, alloc::Error>> {
        let mut bytes = base.0;
        if let Err(error) = alloc::Global.try_grow(&mut bytes, suffix.0.len() + 1) {
            return Err(Rejected::new(Clean(bytes), error));
        }
        let start = bytes.len();
        unsafe { Self::install(&mut bytes, start, suffix) };
        Ok(Self {
            bytes,
            suffix: suffix.0.len() as u8,
        })
    }

    pub const fn has_suffix(&self) -> bool {
        self.suffix != 0
    }

    fn base_len(&self) -> usize {
        self.bytes.len() - 1 - usize::from(self.suffix)
    }

    pub fn try_suffix(&mut self, value: Suffix<'_>) -> Result<(), consume::Error> {
        consume::Error::check(value.0.len(), usize::from(self.suffix))?;
        let start = self.base_len();
        unsafe { Self::install(&mut self.bytes, start, value) };
        self.suffix = value.0.len() as u8;
        Ok(())
    }

    unsafe fn install(bytes: &mut Vec<u8>, start: usize, suffix: Suffix<'_>) {
        unsafe {
            suffix.write(bytes.as_mut_ptr().add(start));
            bytes.set_len(start + suffix.0.len() + 1);
        }
    }

    pub fn as_c_str(&self) -> &std::ffi::CStr {
        unsafe { std::ffi::CStr::from_bytes_with_nul_unchecked(&self.bytes) }
    }

    pub fn into_base(mut self) -> Clean<Vec<u8>> {
        let len = self.base_len();
        unsafe { self.bytes.set_len(len) };
        Clean(self.bytes)
    }

    pub fn into_boxed(self) -> Box<std::ffi::CStr> {
        unsafe { std::ffi::CString::from_vec_with_nul_unchecked(self.bytes) }.into_boxed_c_str()
    }
}

impl From<Box<std::ffi::CStr>> for Terminated {
    fn from(value: Box<std::ffi::CStr>) -> Self {
        Self {
            bytes: std::ffi::CString::from(value).into_bytes_with_nul(),
            suffix: 0,
        }
    }
}
