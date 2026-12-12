use std::cmp;

use crate::depot;

pub struct Tie<'a, K, const INDEXED: bool>(pub &'a K);

impl<K, const INDEXED: bool> Clone for Tie<'_, K, INDEXED> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K, const INDEXED: bool> Copy for Tie<'_, K, INDEXED> {}

impl<K: depot::raw::Address, const INDEXED: bool> PartialEq for Tie<'_, K, INDEXED> {
    fn eq(&self, other: &Self) -> bool {
        !INDEXED || self.0.index() == other.0.index()
    }
}

impl<K: depot::raw::Address, const INDEXED: bool> Eq for Tie<'_, K, INDEXED> {}

impl<K: depot::raw::Address, const INDEXED: bool> PartialOrd for Tie<'_, K, INDEXED> {
    fn partial_cmp(&self, other: &Self) -> Option<cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl<K: depot::raw::Address, const INDEXED: bool> Ord for Tie<'_, K, INDEXED> {
    fn cmp(&self, other: &Self) -> cmp::Ordering {
        if INDEXED {
            self.0.index().cmp(&other.0.index())
        } else {
            cmp::Ordering::Equal
        }
    }
}
