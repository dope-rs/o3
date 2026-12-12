use std::num::NonZero;

use crate::depot::arena::slab::key::{Handle, Parts};

pub mod phase;
pub mod raw;
mod sealed;

pub use sealed::tables::{Peer, Row, Seat, Stored, Table};

pub trait Index: Copy {
    fn index(self) -> usize;
    fn word(self) -> NonZero<u64>;
    fn key(word: Stored<Self>) -> Self;
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal<K> {
    Outside { key: K, index: usize, limit: usize },
    Held { key: K, stored: K },
}

impl<Tag, const MAX: u32> Index for Handle<Tag, MAX> {
    fn index(self) -> usize {
        self.index() as usize
    }

    fn word(self) -> NonZero<u64> {
        self.parts().into_raw()
    }

    fn key(word: Stored<Self>) -> Self {
        Self::from_parts(Parts::from_stored::<Tag>(word.raw()))
    }
}
