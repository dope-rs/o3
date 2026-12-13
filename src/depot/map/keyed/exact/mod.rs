use std::num::NonZero;

use crate::depot::{
    arena::slab::key::{Handle, Parts},
    index,
};

pub mod phase;
mod sealed;

pub use sealed::tables::{Peer, Row, Slot, Stored, Table};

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
        Self::from_parts(Parts::from_stored::<Tag>(index::Stored::exact(word)))
    }
}
