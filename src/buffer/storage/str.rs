use std::str;

use crate::{
    buffer,
    buffer::{resident, storage},
    mem::rc,
};

/// An immutable owner whose complete logical range is valid UTF-8.
#[derive(Debug)]
#[repr(transparent)]
pub struct Str<O: buffer::raw::Source = storage::Shared> {
    owner: O,
}

impl<O: buffer::raw::Source> Str<O> {
    /// # Safety
    /// The source's entire unchanged visible range is valid UTF-8.
    pub(in crate::buffer) unsafe fn new(owner: O) -> Self {
        Self { owner }
    }

    pub fn as_str(&self) -> &str {
        storage::raw::Extent::text(self)
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.owner.as_ref()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.owner.as_ref().len()
    }
}

impl From<Str<storage::Exact>> for Str<resident::Exact<'_>> {
    fn from(value: Str<storage::Exact>) -> Self {
        Self {
            owner: resident::Exact::from_plain(value.owner),
        }
    }
}

impl Str<resident::Exact<'_>> {
    pub fn try_clone(&self) -> Result<Self, rc::Error> {
        Ok(Self {
            owner: self.owner.try_clone()?,
        })
    }
}

impl TryFrom<&mut String> for Str {
    type Error = crate::alloc::Exhausted;

    /// Transfers the text on success; allocation failure leaves it unchanged.
    fn try_from(value: &mut String) -> Result<Self, Self::Error> {
        let owner = storage::raw::Tag::try_vec(value)?;
        Ok(Self { owner })
    }
}

const _: () = {
    assert!(size_of::<Str>() == size_of::<storage::Shared>());
    assert!(size_of::<Result<Str, crate::alloc::Exhausted>>() == size_of::<Str>());
    assert!(size_of::<Str<resident::Exact<'static>>>() == size_of::<usize>());
};
