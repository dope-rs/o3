use crate::depot::map::keyed::exact::{Index, Peer, Row, Seat, Table, phase};

pub trait Init<'a, K: Index + 'a, V: 'a, H: 'a>: Into<Seat<'a, K, V, H, phase::Vacant>> {
    /// # Safety
    /// The value behind the vacant seat's `get_mut` is initialised.
    unsafe fn assume_init(self) -> Seat<'a, K, V, H, phase::Occupied> {
        unsafe { self.into().publish() }
    }
}

pub trait Adopt<'a, K: Index + 'a, V: 'a, H: 'a>: Into<(&'a mut Table<K, V, H>, usize)> {
    /// # Safety
    /// The index names an occupied row of this table.
    unsafe fn occupied(self) -> Seat<'a, K, V, H, phase::Occupied> {
        let (table, index) = self.into();
        unsafe { table.adopt(index) }
    }
}

pub trait Peek<'a, K: Index + 'a, V: 'a>: Into<(&'a [Row<K, V>], usize)> {
    /// # Safety
    /// The index names an occupied row of these rows.
    unsafe fn peer(self) -> Peer<'a, K, V> {
        let (rows, index) = self.into();
        unsafe { Row::peer(rows, index) }
    }
}

impl<'a, K: Index, V, H> Init<'a, K, V, H> for Seat<'a, K, V, H, phase::Vacant> {}

impl<'a, K: Index, V, H> Adopt<'a, K, V, H> for (&'a mut Table<K, V, H>, usize) {}

impl<'a, K: Index, V> Peek<'a, K, V> for (&'a [Row<K, V>], usize) {}
