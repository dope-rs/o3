use std::num::NonZero;

use crate::{
    base::marker::ThreadBound,
    buffer::{
        storage::{inline::Bytes, text::Terminated},
        write::consume,
    },
    mem::Rejected,
};

#[derive(Debug)]
#[repr(transparent)]
pub struct InlineNul<const CAP: usize>(Bytes<CAP>, ThreadBound);

impl<const CAP: usize> InlineNul<CAP> {
    pub fn try_join(
        head: &std::ffi::CStr,
        middle: &[NonZero<u8>],
        tail: &std::ffi::CStr,
    ) -> Result<Self, consume::Error> {
        let mut bytes = Bytes::new();
        bytes.try_replace(
            0,
            CAP,
            [
                head.to_bytes(),
                Terminated::bytes(middle),
                tail.to_bytes_with_nul(),
            ],
        )?;
        Ok(Self(bytes, ThreadBound::NEW))
    }

    pub fn as_c_str(&self) -> &std::ffi::CStr {
        unsafe { std::ffi::CStr::from_bytes_with_nul_unchecked(self.0.as_ref()) }
    }
}

#[derive(Debug)]
#[repr(transparent)]
pub struct Prefixes(Vec<u8>, ThreadBound);

impl Prefixes {
    pub fn try_each<const SEP: u8, E>(
        input: Box<std::ffi::CStr>,
        mut visit: impl FnMut(&std::ffi::CStr) -> Result<(), E>,
    ) -> Result<Self, Rejected<Self, E>> {
        const { assert!(SEP != 0) }
        let mut bytes = input.into_c_string().into_bytes_with_nul();
        for at in 1..bytes.len() - 1 {
            if bytes[at] != SEP || bytes[at - 1] == SEP {
                continue;
            }
            bytes[at] = 0;
            let result =
                visit(unsafe { std::ffi::CStr::from_bytes_with_nul_unchecked(&bytes[..=at]) });
            bytes[at] = SEP;
            if let Err(error) = result {
                return Err(Rejected::new(Self(bytes, ThreadBound::NEW), error));
            }
        }
        Ok(Self(bytes, ThreadBound::NEW))
    }

    pub fn as_c_str(&self) -> &std::ffi::CStr {
        unsafe { std::ffi::CStr::from_bytes_with_nul_unchecked(&self.0) }
    }
}
