use std::ptr;

use crate::depot::map::direct;

/// A direct-address row admitted occupied in its original table.
pub struct Occupied<'a, K: crate::depot::raw::Key, V> {
    pub(in crate::depot::map::direct) table: &'a mut direct::Table<K, V>,
    pub(in crate::depot::map::direct) row: ptr::NonNull<direct::raw::Entry<K, V>>,
}

impl<K: crate::depot::raw::Key, V> Occupied<'_, K, V> {
    pub fn key(&self) -> K {
        // SAFETY: only the resident key is read, independently of any payload loan.
        unsafe { direct::raw::Entry::identity(self.row) }
    }

    pub fn get(&self) -> &V {
        unsafe { direct::raw::Entry::payload(self.row).as_ref() }
    }

    pub fn remove(self) -> V {
        unsafe { self.table.vacate(self.row).read() }
    }

    pub fn discard(self) {
        unsafe { self.table.vacate(self.row).drop_in_place() };
    }
}
