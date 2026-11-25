use crate::buffer;
pub(in crate::buffer::segments) mod nonempty;
pub(in crate::buffer::segments) mod owners;

use crate::buffer::segments::{Count, Many, Nonempty};

/// Physical owner cardinality preserved through consuming classification.
#[derive(Debug)]
pub enum Shape<T: buffer::raw::Segment> {
    Empty,
    One(buffer::storage::NonEmpty<T>),
    Many(Many<T>),
}

impl<T: buffer::raw::Segment> From<buffer::storage::NonEmpty<T>> for Shape<T> {
    fn from(item: buffer::storage::NonEmpty<T>) -> Self {
        Self::One(item)
    }
}

impl<T: buffer::raw::Segment> Shape<T> {
    pub fn into_nonempty(self) -> Option<Nonempty<T>> {
        match self {
            Self::Empty => None,
            Self::One(owner) => Some(Nonempty::One(owner)),
            Self::Many(owners) => Some(Nonempty::Many(owners)),
        }
    }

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

impl<T: buffer::raw::Segment> From<T> for Shape<T> {
    fn from(owner: T) -> Self {
        match buffer::storage::NonEmpty::try_new(owner) {
            Ok(owner) => Self::One(owner),
            Err(_) => Self::Empty,
        }
    }
}

impl<T: buffer::raw::Segment> From<crate::buffer::segments::Chain<T>> for Shape<T> {
    fn from(source: crate::buffer::segments::Chain<T>) -> Self {
        source.into_shape()
    }
}
