use std::{num::NonZero, ops::Deref};

use crate::{
    buffer::{
        self,
        bytes::bounded,
        resident, storage,
        storage::{Str, alloc, text::cut::Point},
    },
    mem::credit,
};

#[repr(transparent)]
pub struct Fields<'a, const N: usize>(Option<buffer::raw::Slices<'a, N>>);

impl<'a, const N: usize> Fields<'a, N> {
    pub fn new<const M: usize>(values: [bounded::Text<'a, M>; N]) -> Self {
        const { assert!(N == 0 || M <= u32::MAX as usize / N) }
        let mut len = 0u32;
        let bytes = values.map(|field| {
            let bytes = field.as_str().as_bytes();
            len += bytes.len() as u32;
            bytes
        });
        // SAFETY: N complete fields of at most M bytes have this exact, representable sum.
        Self(NonZero::new(len).map(|size| unsafe { buffer::raw::Slices::new(size, bytes) }))
    }

    pub fn len(&self) -> u32 {
        self.0.as_ref().map_or(0, |slices| slices.len().get())
    }

    pub const fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    pub fn try_owned(self) -> Result<Str<storage::Exact>, crate::alloc::Exhausted> {
        let owner = self
            .0
            .map_or(Ok(storage::Exact::new()), buffer::raw::Slices::try_owned)?;
        // SAFETY: the exact copy concatenates complete UTF-8 fields in order.
        Ok(unsafe { Str::new(owner) })
    }

    pub fn try_copy<'d>(
        self,
        budget: resident::Budget<'d>,
    ) -> Result<Str<resident::Exact<'d>>, alloc::Error<credit::Error>> {
        let owner = self
            .0
            .map_or(Ok(resident::Exact::new()), |s| s.try_copy(budget))?;
        // SAFETY: the exact copy concatenates complete UTF-8 fields in order.
        Ok(unsafe { Str::new(owner) })
    }
}

#[repr(C)]
pub struct Fold<B, D = (), I = u16> {
    text: B,
    cut: I,
    data: D,
}

type Joined<'d, T> = Fold<Str<resident::Exact<'d>>, T, u32>;

impl Fields<'_, 2> {
    pub fn try_join<'d, T>(
        self,
        budget: resident::Budget<'d>,
        data: T,
    ) -> Result<Joined<'d, T>, alloc::Error<credit::Error>> {
        let cut = self.0.as_ref().map_or(0, |s| s.slices()[0].len() as u32);
        Ok(Fold {
            text: self.try_copy(budget)?,
            cut,
            data,
        })
    }
}

const _: () =
    assert!(size_of::<Joined<'static, u32>>() == size_of::<usize>() + 2 * size_of::<u32>());

impl<'a> Fold<&'a str> {
    pub const fn try_bound<const LIMIT: usize>(point: Point<'a>) -> Option<Self> {
        const { assert!(LIMIT <= u16::MAX as usize) }
        let text = point.as_str();
        if text.len() > LIMIT {
            return None;
        }
        Some(Self {
            text,
            cut: point.index() as u16,
            data: (),
        })
    }

    pub fn try_lower<D>(self, data: D) -> Result<Fold<Box<str>, D>, crate::alloc::Exhausted> {
        Ok(Fold {
            text: crate::alloc::Global.try_lower(self.text)?.into_boxed_str(),
            cut: self.cut,
            data,
        })
    }
}

impl<B: Deref<Target = str>, D, I: Copy + Into<u32>> Fold<B, D, I> {
    pub fn parts(&self) -> (&str, &str) {
        unsafe { super::split_at(self.as_str(), self.cut.into() as usize) }
    }

    pub fn prefix(&self) -> &str {
        self.parts().0
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub const fn data(&self) -> &D {
        &self.data
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
}
