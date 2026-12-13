use std::{mem, str};

use crate::{
    alloc,
    buffer::{self, write},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinError {
    Text { valid: usize, error: Option<usize> },
    Allocation(alloc::Error),
}

impl JoinError {
    fn at(base: usize, error: str::Utf8Error) -> Self {
        Self::Text {
            valid: base + error.valid_up_to(),
            error: error.error_len(),
        }
    }
}

pub struct Join<'a, 'b>(write::Suffix<'a, 'b>);

impl<'a, 'b> Join<'a, 'b> {
    pub fn try_new(head: &'a mut Vec<u8>, tail: &'b [u8]) -> Result<Self, JoinError> {
        let (rest, start) = match str::from_utf8(head) {
            Ok(_) => (tail, head.len()),
            Err(error) if error.error_len().is_some() => return Err(JoinError::at(0, error)),
            Err(error) => {
                let base = error.valid_up_to();
                unsafe {
                    let prefix = head.get_unchecked(base..);
                    let width = prefix.get_unchecked(0).leading_ones() as usize;
                    let needed = (width - prefix.len()).min(tail.len());
                    let (more, rest) = tail.split_at_unchecked(needed);
                    let mut unit = [mem::MaybeUninit::<u8>::uninit(); 4];
                    buffer::raw::Transfer::copy_to(&(prefix, more), unit.as_mut_ptr().cast());
                    let bytes = unit
                        .get_unchecked(..prefix.len() + needed)
                        .assume_init_ref();
                    str::from_utf8(bytes).map_err(|e| JoinError::at(base, e))?;
                    (rest, head.len() + needed)
                }
            }
        };
        str::from_utf8(rest).map_err(|e| JoinError::at(start, e))?;
        Ok(Self(
            write::Suffix::try_reserve(head, tail).map_err(JoinError::Allocation)?,
        ))
    }

    pub fn commit(self) -> String {
        unsafe { String::from_utf8_unchecked(mem::take(self.0.commit())) }
    }
}
