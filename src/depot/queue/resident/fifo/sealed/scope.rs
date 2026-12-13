use std::{marker::PhantomData, num::NonZero};

use crate::base::cell::region;
use crate::depot::{
    Bounds,
    queue::{
        At,
        resident::{self, fifo::Index},
    },
};

/// The invariant identity of one FIFO's immutable lane extent.
pub struct Scope<'scope> {
    lanes: NonZero<usize>,
    brand: PhantomData<fn(&'scope ()) -> &'scope ()>,
}

impl<'scope> Scope<'scope> {
    pub const fn new<N>(lanes: NonZero<usize>, _: region::Seed<'scope, (), N>) -> Self {
        Self {
            lanes,
            brand: PhantomData,
        }
    }
}

impl resident::Extent for Scope<'_> {
    fn count(self) -> NonZero<usize> {
        self.lanes
    }
}

impl<'scope, W> resident::Lanes<W, Scope<'scope>> {
    pub fn try_index(&self, index: usize) -> Result<Index<'scope>, Bounds<usize, NonZero<u32>>> {
        Ok(Index {
            lane: self.try_key(index)?,
            brand: PhantomData,
        })
    }

    /// Borrows a lane admitted by this scope's only FIFO.
    pub fn lane(&self, index: Index<'scope>) -> At<'_, Self, resident::Lane> {
        unsafe { At::new(self, index.lane) }
    }
}
