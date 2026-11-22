use std::{mem, num::NonZero, ptr};

use crate::{
    buffer,
    buffer::{
        hold, segments,
        segments::{Chain, Many, chain::edit, handles},
        storage::NonEmpty,
    },
};

/// A nonempty sequence whose remaining owners stay in their original pool.
#[repr(transparent)]
pub struct Pooled<T: buffer::raw::Segment>(Chain<T>);

pub enum Members<'a, T: buffer::raw::Segment> {
    One(&'a NonEmpty<T>),
    Many(&'a Many<T>),
}

impl<T: buffer::raw::Segment> From<Many<T>> for Pooled<T> {
    fn from(source: Many<T>) -> Self {
        Self(source.into())
    }
}

impl<T: buffer::raw::Segment> Pooled<T> {
    pub fn members(&self) -> Members<'_, T> {
        let sequence = &self.0;
        // SAFETY: construction and each head removal preserve a nonempty sequence.
        match unsafe { sequence.key.occupied() } {
            handles::Occupied::Single(index) => {
                // SAFETY: the retained single key owns this initialized item.
                Members::One(unsafe { handles::nodes(&sequence.handle).value(index) })
            }
            handles::Occupied::Multi(_) => {
                // SAFETY: Many is transparent over Chain and this multi key retains its descriptor.
                Members::Many(unsafe { &*ptr::from_ref(sequence).cast::<Many<T>>() })
            }
        }
    }

    /// Returns the length and resident bytes of a fully covered head when another owner follows.
    pub fn discard_before(&mut self, covered: usize) -> Option<(NonZero<usize>, usize)> {
        let sequence = &mut self.0;
        // SAFETY: this exclusive owner retains at least one pooled node.
        let handles::Occupied::Multi(index) = (unsafe { sequence.key.occupied() }) else {
            return None;
        };
        edit::Multi { sequence, index }.discard_before(covered)
    }
}

impl<T: buffer::raw::Segment> From<Pooled<T>> for hold::Charge {
    fn from(source: Pooled<T>) -> Self {
        let mut chain = source.0;
        let key = mem::replace(&mut chain.key, segments::Key::EMPTY);
        // SAFETY: the detached key transfers this Pooled owner's entire nonempty sequence.
        match unsafe { key.occupied() } {
            handles::Occupied::Single(index) => {
                // SAFETY: this key transfers its sole node to the local owner.
                let owner = unsafe { handles::nodes(&chain.handle).detached(index) };
                let item = owner.get();
                Self::from_owner(item.len().get(), buffer::Residency::resident(item))
            }
            handles::Occupied::Multi(index) => {
                let mut charge = Self::default();
                // SAFETY: this detached multi key transfers its full node partition.
                charge.resident_bytes = unsafe {
                    Chain::<T>::release_many(&chain.handle, index, |item| {
                        charge.count_member(item.get_ref())
                    })
                };
                charge
            }
        }
    }
}

const _: () = {
    assert!(size_of::<Pooled<buffer::storage::Shared>>() == 2 * size_of::<usize>());
    assert!(
        size_of::<Option<Pooled<buffer::storage::Shared>>>()
            == size_of::<Pooled<buffer::storage::Shared>>()
    );
};
