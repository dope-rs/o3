use crate::{
    base::num::bounded,
    buffer::{bytes::bounded::MAX, segments, storage},
};

pub(super) mod pair;
pub(super) mod parts;
pub(super) mod stripes;
pub(super) mod vectors;

type Bound = bounded::raw::U32<0, { MAX as u32 }>;
type Overflow = bounded::Overflow<{ MAX as u32 }>;

pub trait Sealed {}

impl<O> Sealed for storage::Shared<O> {}
impl<I: Copy, R: Copy> Sealed for segments::raw::Data<'_, I, R> {}
