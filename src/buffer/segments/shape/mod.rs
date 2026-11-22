use crate::buffer;
pub(in crate::buffer::segments) mod nonempty;
pub(in crate::buffer::segments) mod owners;

use crate::buffer::segments::{Count, Many};

/// Physical owner cardinality preserved through consuming classification.
#[derive(Debug)]
pub enum Shape<T: buffer::raw::Segment> {
    Empty,
    One(buffer::storage::NonEmpty<T>),
    Many(Many<T>),
}

impl<T: buffer::raw::Segment> Shape<T> {
    pub fn len(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::One(owner) => owner.len().get(),
            Self::Many(owners) => owners.len().get(),
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    pub fn count(&self) -> Count {
        match self {
            Self::Empty => Count::EMPTY,
            Self::One(_) => Count::ONE,
            Self::Many(owners) => Count::new(buffer::raw::Sequence::totals(&owners).count.get()),
        }
    }

    pub fn contiguous(&self) -> Option<&[u8]> {
        match self {
            Self::Empty => Some(&[]),
            Self::One(owner) => Some(owner.as_ref()),
            Self::Many(_) => None,
        }
    }

    pub fn segments(&self) -> impl ExactSizeIterator<Item = &[u8]> + iter::FusedIterator {
        self.owners().map(AsRef::as_ref)
    }
}
use std::iter;
