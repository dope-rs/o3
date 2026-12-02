use std::{marker, ops};

use crate::buffer::{self, bytes::scope};

/// Bounds selected from the immutable owner with this invariant identity.
#[derive(Debug)]
pub struct Range<'id> {
    pub(in crate::buffer::bytes::scope) bounds: ops::Range<usize>,
    pub(in crate::buffer::bytes::scope) brand: marker::PhantomData<*mut &'id ()>,
}

impl<'id> Range<'id> {
    pub(in crate::buffer::bytes::scope) fn new(
        source: scope::View<'_, 'id>,
        bounds: ops::Range<usize>,
    ) -> Self {
        Self {
            bounds,
            brand: source.brand,
        }
    }

    pub(in crate::buffer) fn select_max<const SUFFIX: bool, S: buffer::raw::Store>(
        source: &'id mut S,
        max: usize,
    ) -> usize {
        let end = source.as_ref().len();
        let amount = max.min(end);
        let bounds = if SUFFIX { amount..end } else { 0..amount };
        // SAFETY: clamping places both possible ranges within the original source.
        S::project(unsafe { buffer::raw::Input::from_parts(source, bounds) });
        amount
    }
}

impl Range<'_> {
    pub(in crate::buffer) fn into_inner(self) -> ops::Range<usize> {
        self.bounds
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.bounds.end - self.bounds.start
    }
}

const _: () = assert!(size_of::<Range<'static>>() == 2 * size_of::<usize>());
