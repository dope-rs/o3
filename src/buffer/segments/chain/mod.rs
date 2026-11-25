pub(in crate::buffer::segments) mod sequence;
use std::{marker, mem, num};

use many::Many;
use segments::{Front, Handle, Pool, handles::Occupied};
use storage::alloc;

use crate::{
    buffer,
    buffer::{
        segments,
        segments::Key,
        storage,
        storage::regions,
        write::{self, consume, consume::Consume},
    },
};

pub(in crate::buffer::segments) mod front;
pub(in crate::buffer::segments) mod many;
pub(in crate::buffer::segments) mod pooled;

impl<T: buffer::raw::Segment> Chain<T> {
    pub fn try_flatten(&self) -> Result<storage::Shared, storage::AllocError> {
        use storage::AllocError;

        let len = self.len();
        consume::Error::check(len, u32::MAX as usize).map_err(AllocError::Capacity)?;
        let Some(capacity) = num::NonZero::<u32>::new(len as u32) else {
            return Ok(storage::Shared::new());
        };
        // SAFETY: admission covers the exact byte sum of this retained immutable chain.
        let init = unsafe { regions::try_init(capacity, self.segments(), ()) }
            .map_err(alloc::Error::into_alloc)
            .map_err(AllocError::Exhausted)?;
        Ok(init.into_buf().into())
    }
}

impl<T: buffer::raw::Segment> Chain<T> {
    pub fn into_shape(mut self) -> segments::Shape<T> {
        let index = match self.key.state() {
            None => return segments::Shape::Empty,
            Some(Occupied::Single(index)) => index,
            // SAFETY: this decoded multi key owns its exact initialized descriptor.
            Some(Occupied::Multi(_)) => return segments::Shape::Many(unsafe { Many::new(self) }),
        };
        // SAFETY: this decoded single key transfers its original slot.
        segments::Shape::One(unsafe { self.unlink_one(index) }.take().0)
    }
}

impl<T: buffer::raw::Segment, H: segments::Handle<T>> buffer::Residency for Chain<T, H> {
    fn resident(&self) -> usize {
        Chain::resident(self)
    }
}

// SAFETY: the immutable sequence owns both the exact byte total and every node.
unsafe impl<T: buffer::raw::Segment, H: segments::Handle<T>> buffer::raw::Chunks for Chain<T, H> {
    type Cursor<'data>
        = segments::Cursor<'data, T>
    where
        Self: 'data;

    fn len(&self) -> usize {
        Chain::len(self)
    }

    fn chunks(&self) -> Self::Cursor<'_> {
        segments::Cursor::new(self)
    }
}

impl<T: buffer::raw::Segment> Consume for Chain<T> {
    fn remaining(&self) -> usize {
        self.len()
    }

    fn try_consume(&mut self, amount: usize) -> Result<(), consume::Error> {
        segments::Drain::try_new(self, amount)?.commit();
        Ok(())
    }

    fn consume_max(&mut self, max: usize) -> usize {
        let amount = max.min(self.len());
        segments::Drain {
            target: self,
            amount,
        }
        .commit();
        amount
    }
}

const _: () = {
    assert!(mem::size_of::<Chain<storage::Shared>>() <= 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Option<Chain<storage::Shared>>>() <= 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<&'static mut Chain<storage::Shared>>() == mem::size_of::<usize>());
};

impl<T: buffer::raw::Segment, H: segments::Handle<T>> Chain<T, H> {
    pub fn pop_segment(&mut self) -> Option<T> {
        self.pop_item().map(storage::NonEmpty::into_storage)
    }
}

/// Editable chain owning its complete topology.
#[derive(Debug)]
#[repr(C)]
pub struct Chain<T, H: Handle<T> = Pool<T>> {
    pub(in crate::buffer::segments) handle: H,
    pub(in crate::buffer::segments) key: Key,
    pub(in crate::buffer::segments) owner: marker::PhantomData<fn() -> T>,
}

impl<T, H: Handle<T>> Chain<T, H> {
    pub(in crate::buffer::segments) const fn new(handle: H) -> Self {
        Self {
            handle,
            key: Key::EMPTY,
            owner: marker::PhantomData,
        }
    }
}

pub(in crate::buffer::segments) mod edit;
pub(in crate::buffer::segments) mod prefix;
pub(in crate::buffer::segments) mod view;

impl<T: buffer::raw::Segment, H: Handle<T>> Chain<T, H> {
    pub fn front_entry(&mut self) -> Option<segments::Front<'_, T, H>> {
        if self.key.is_empty() {
            return None;
        }
        Some(segments::Front { sequence: self })
    }

    /// Returns an empty owner unchanged, or None after insertion.
    pub fn try_push(
        &mut self,
        value: T,
    ) -> Result<Option<T>, crate::mem::Rejected<storage::NonEmpty<T>, segments::Error>> {
        let item = match storage::NonEmpty::try_new(value) {
            Ok(item) => item,
            Err(empty) => return Ok(Some(empty.into_parts().0)),
        };
        self.try_insert(item).map(|_| None)
    }

    pub(in crate::buffer::segments) fn pop_item(&mut self) -> Option<storage::NonEmpty<T>> {
        self.front_entry().map(Front::take)
    }
}

impl<T: buffer::raw::Segment, H: segments::Handle<T>> Chain<T, H> {
    /// Copies and releases every segment in order, preserving both sides on rejection.
    /// The caller commits `target` to publish the copied bytes.
    pub fn try_drain(&mut self, target: &mut write::Spare<'_>) -> Result<(), consume::Error> {
        use buffer::raw::SliceExt as _;

        let Some(key) = self.key.state() else {
            return Ok(());
        };
        // SAFETY: this exclusive loan retains the selected owner through admission.
        let len = unsafe { self.occupied_at(&key) }.len();
        consume::Error::check(len, target.remaining())?;
        // SAFETY: admission retains this exclusive suffix for the complete chain.
        let mut pointer = unsafe { target.pointer.as_ptr().add(target.len()).cast::<u8>() };
        match unsafe { self.detach(key) } {
            sequence::Retiring::One(owner) => unsafe { owner.get().as_ref().copy_to(pointer) },
            sequence::Retiring::Many(nodes, _descriptor) => {
                for owner in nodes {
                    let bytes = owner.get().as_ref();
                    // SAFETY: admission covers every segment, kept live through its own copy.
                    unsafe {
                        bytes.copy_to(pointer);
                        pointer = pointer.add(bytes.len());
                    }
                }
            }
        }
        target.len += len as u32;
        Ok(())
    }
}
