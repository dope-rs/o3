use std::{ops::Range, str};

use crate::buffer::storage::Str;

#[derive(Debug)]
pub struct Prefix<'a> {
    input: &'a [u8],
    end: usize,
}

impl<'a> Prefix<'a> {
    pub const fn new(input: &'a [u8]) -> Self {
        Self { input, end: 0 }
    }

    pub const fn input(&self) -> &'a [u8] {
        self.input
    }

    pub fn as_str(&self) -> &'a str {
        unsafe { str::from_utf8_unchecked(self.input.get_unchecked(..self.end)) }
    }

    pub fn try_until<const STOPS: u128>(&mut self) -> Result<(&'a str, Option<u8>), Range<usize>> {
        let mut end = self.end;
        let stop = loop {
            let Some(&byte) = self.input.get(end) else {
                break None;
            };
            if Str::is_allowed::<STOPS>(byte) {
                break Some(byte);
            }
            let start = end;
            end += 1;
            if byte.is_ascii() {
                continue;
            }
            while let Some(0x80..=0xff) = self.input.get(end) {
                end += 1;
            }
            if let Err(error) = str::from_utf8(&self.input[start..end]) {
                let first = start + error.valid_up_to();
                self.end = first;
                let last = match error.error_len() {
                    Some(len) => first + len,
                    None => end,
                };
                return Err(first..last);
            }
        };
        self.end = end;
        let prefix = self.as_str();
        self.end += usize::from(stop.is_some());
        Ok((prefix, stop))
    }

    pub fn take_ascii<const N: usize>(&mut self) -> Option<&'a [u8; N]> {
        let bytes = self.input[self.end..].first_chunk::<N>()?;
        if !bytes.is_ascii() {
            return None;
        }
        self.end += N;
        Some(bytes)
    }
}
