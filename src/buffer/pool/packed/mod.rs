use crate::buffer::pool;

pub mod fold;
mod sealed;

pub use sealed::{
    field::{Error, Field},
    records::{Iter, Records},
    value::{Grow, Value},
};

pub const LEN: usize = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record<'a> {
    pub name: &'a [u8],
    pub value: &'a [u8],
    pub flag: bool,
    pub tag: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Start {
        available: usize,
    },
    Header {
        offset: usize,
        available: usize,
    },
    Flag {
        offset: usize,
        value: u8,
    },
    Payload {
        offset: usize,
        required: usize,
        available: usize,
    },
}

pub(super) fn component(len: usize) -> Result<u32, usize> {
    if len > u32::MAX as usize {
        return Err(len);
    }
    Ok(len as u32)
}

pub(super) fn header(name: u32, value: u32, flag: bool) -> [u8; LEN] {
    let [n0, n1, n2, n3] = name.to_ne_bytes();
    let [v0, v1, v2, v3] = value.to_ne_bytes();
    [n0, n1, n2, n3, v0, v1, v2, v3, flag as u8]
}

const _: () = {
    assert!(usize::BITS >= 64);
    assert!(size_of::<Iter<'static>>() == size_of::<&[u8]>());
    assert!(size_of::<Option<Records<pool::Span>>>() == size_of::<pool::Span>());
};
