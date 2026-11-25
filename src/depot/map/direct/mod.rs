//! Fixed direct-address maps.

use std::{marker, ptr};

pub use error::Error;
pub use occupied::Occupied;
pub use vacant::Vacant;

use crate::{
    alloc::array,
    depot::{
        capacity,
        index::{Initialized, Stored},
        map::direct,
        queue::links,
    },
};

mod error;

mod occupied;
pub(in crate::depot) mod raw;
mod vacant;

/// One-allocation direct table for caller-owned exact keys.
pub struct Table<K: crate::depot::raw::Key, V> {
    pub(in crate::depot) block: array::Block<raw::Entry<K, V>, capacity::Count, capacity::Count>,
}

impl<K: crate::depot::raw::Key, V> Table<K, V> {
    /// Allocates and initializes one exact backing table.
    pub fn try_new(capacity: capacity::Count) -> Result<Self, crate::alloc::Error> {
        let block = array::Block::try_new(capacity, capacity::Count::EMPTY)?
            .repeat_with(raw::Entry::vacant);
        Ok(Self { block })
    }

    pub const fn capacity(&self) -> usize {
        self.block.extent().get()
    }

    pub const fn len(&self) -> usize {
        self.block.state().get()
    }

    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<K: crate::depot::raw::Key, V> Table<K, V> {
    /// # Safety
    /// `index` is occupied in this exact table for the retained borrow.
    pub(in crate::depot) unsafe fn value(&self, index: links::Index) -> &V {
        unsafe {
            self.block
                .get_unchecked(index.get())
                .value
                .assume_init_ref()
        }
    }

    /// # Safety
    /// `index` is occupied in this exact table, which remains exclusively owned.
    pub(in crate::depot) unsafe fn vacate(&mut self, index: links::Index) -> ptr::NonNull<V> {
        // SAFETY: this occupied index belongs to the retained allocation.
        let slot = unsafe { self.block.as_mut_ptr().add(index.get()) };
        let len = self.block.state_mut();
        *len = capacity::Count::new((len.get() - 1) as u32);
        // SAFETY: only the exact key is changed; the payload stays at its original address.
        unsafe {
            ptr::addr_of_mut!((*slot).key).write(K::VACANT);
            ptr::NonNull::new_unchecked(ptr::addr_of_mut!((*slot).value).cast())
        }
    }

    pub fn get(&self, key: K) -> Option<&V> {
        let slot = self.block.get(key.index())?;
        (slot.key == key.into_raw()).then(|| unsafe { slot.value.assume_init_ref() })
    }

    pub fn entry_at(&self, index: usize) -> Option<(K, &V)> {
        self.block.get(index)?.read()
    }

    pub fn key_at(&self, index: usize) -> Option<K> {
        self.block.get(index)?.read().map(|(key, _)| key)
    }

    pub fn iter(&self) -> impl Iterator<Item = (K, &V)> {
        self.block.iter().filter_map(raw::Entry::read)
    }

    /// Returns the raw address and complete identity of the admitted slot.
    pub fn project<P>(
        live: crate::depot::raw::Proof<(&Self, links::Index), Initialized<P>>,
    ) -> (ptr::NonNull<V>, K) {
        let (read, index) = live.into_inner();
        // SAFETY: the retained proof names this initialized slot and its emitted key.
        unsafe {
            let slot = read.block.as_ptr().add(index.get());
            let key = K::from_raw(Stored::new(ptr::addr_of!((*slot).key).read()));
            let value = ptr::NonNull::new_unchecked(ptr::addr_of!((*slot).value).cast_mut().cast());
            (value, key)
        }
    }
}

impl<K: crate::depot::raw::Key, V> Table<K, V> {
    pub fn entry(&mut self, key: K) -> Option<direct::Occupied<'_, K, V>> {
        let slot = self.block.get(key.index())?;
        (slot.key == key.into_raw()).then_some(direct::Occupied {
            table: self,
            key,
            plane: marker::PhantomData,
        })
    }

    pub fn try_vacant(&mut self, key: K) -> Result<direct::Vacant<'_, K, V>, direct::Error<K>> {
        let index = key.index();
        let slot = self.block.get(index).ok_or(direct::Error::Outside {
            key,
            index,
            capacity: self.capacity(),
        })?;
        if let Some((stored, _)) = slot.read() {
            return Err(direct::Error::Occupied { key, stored });
        }
        Ok(direct::Vacant {
            table: self,
            key,
            plane: marker::PhantomData,
        })
    }

    pub fn vacant(&mut self, key: K) -> Option<direct::Vacant<'_, K, V>> {
        let slot = self.block.get(key.index())?;
        (slot.key == K::VACANT).then_some(direct::Vacant {
            table: self,
            key,
            plane: marker::PhantomData,
        })
    }

    pub fn clear(&mut self) {
        if self.is_empty() {
            return;
        }
        let (len, entries) = self.block.parts_mut();
        for entry in entries {
            if entry.key != K::VACANT {
                *entry = raw::Entry::vacant();
            }
        }
        *len = capacity::Count::EMPTY;
    }
}
