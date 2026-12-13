use crate::{
    alloc::{self, array},
    buffer::{
        View,
        pool::{
            self, Frozen, Owned, Span,
            owners::{self, Plain},
            state,
        },
        storage::text::tagged,
        write::consume,
    },
};
use std::{
    mem::{self, ManuallyDrop, MaybeUninit},
    num::NonZero,
    ptr::{self, NonNull},
    slice,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LayoutError {
    Overflow,
    Records(alloc::Overflow),
    Bytes(pool::LayoutError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AllocError {
    Records(alloc::Exhausted),
    Slots(alloc::Error),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Full {
    Records(NonZero<usize>),
    Bytes(consume::Error),
}

#[derive(Clone, Copy)]
pub struct Plan<T: Copy> {
    records: array::Plan<Entry<T>, NonZero<usize>>,
    width: NonZero<usize>,
    bytes: pool::Layout,
}

#[derive(Clone, Copy)]
struct Entry<T> {
    position: T,
    start: u32,
    end: u32,
}

struct Slot<T> {
    entries: NonNull<MaybeUninit<Entry<T>>>,
    width: NonZero<usize>,
    len: usize,
}

pub struct Storage<T: Copy> {
    records: array::raw::Block<MaybeUninit<Entry<T>>, NonZero<usize>>,
    slots: array::raw::Block<MaybeUninit<Slot<T>>, usize>,
    width: NonZero<usize>,
    bytes: pool::Layout,
}

pub struct Store<T: Copy> {
    slots: NonNull<Slot<T>>,
    bytes: ManuallyDrop<pool::Pool>,
}

pub struct Batch<T: Copy, const K: u8, const N: usize, S = state::Uninit> {
    slot: NonNull<Slot<T>>,
    bytes: ManuallyDrop<Span<Plain, Owned, S>>,
}

impl<T: Copy> Plan<T> {
    pub fn try_new(
        slots: NonZero<usize>,
        width: NonZero<usize>,
        capacity: NonZero<usize>,
    ) -> Result<Self, LayoutError> {
        let extent = slots.checked_mul(width).ok_or(LayoutError::Overflow)?;
        Ok(Self {
            records: array::Plan::try_new(extent).map_err(LayoutError::Records)?,
            width,
            bytes: pool::Layout::new(slots.get(), capacity.get()).map_err(LayoutError::Bytes)?,
        })
    }

    pub const fn bytes(self) -> usize {
        self.bytes.bytes()
    }

    pub fn try_allocate(self) -> Result<Storage<T>, AllocError> {
        Ok(Storage {
            records: self.records.try_allocate(()).map_err(AllocError::Records)?,
            slots: array::raw::Block::try_new(self.bytes.slots() as usize, ())
                .map_err(AllocError::Slots)?,
            width: self.width,
            bytes: self.bytes,
        })
    }
}

impl<T: Copy> Storage<T> {
    pub fn try_pool(mut self) -> Result<Store<T>, alloc::Exhausted> {
        let bytes = pool::Pool::try_from(self.bytes)?;
        let records = unsafe { NonNull::new_unchecked(self.records.as_mut_ptr()) };
        let width = self.width;
        for (index, slot) in self.slots.iter_mut().enumerate() {
            slot.write(Slot {
                entries: unsafe { records.add(index * width.get()) },
                width,
                len: 0,
            });
        }
        let slots = unsafe { NonNull::new_unchecked(self.slots.as_mut_ptr().cast()) };
        mem::forget(self);
        Ok(Store {
            slots,
            bytes: ManuallyDrop::new(bytes),
        })
    }
}

impl<T: Copy> Store<T> {
    pub fn acquire<const K: u8, const N: usize>(&self) -> Option<Batch<T, K, N>> {
        let bytes = self.bytes.acquire()?;
        let mut slot = unsafe { self.slots.add(bytes.index()) };
        unsafe { slot.as_mut() }.len = 0;
        Some(Batch {
            slot,
            bytes: ManuallyDrop::new(bytes),
        })
    }
}

impl<T> Slot<T> {
    unsafe fn retire(slot: NonNull<Self>, index: usize, count: usize) {
        if count != 0 {
            unsafe {
                let first = slot.sub(index);
                let Self { entries, width, .. } = first.as_ref();
                let values = ptr::slice_from_raw_parts_mut(entries.as_ptr(), width.get() * count);
                drop(Box::from_raw(values));
                drop(Box::from_raw(ptr::slice_from_raw_parts_mut(
                    first.as_ptr(),
                    count,
                )));
            }
        }
    }
}

impl<T: Copy> Drop for Store<T> {
    fn drop(&mut self) {
        unsafe {
            let count = owners::raw::Ptr::release_root(&mut self.bytes);
            Slot::retire(self.slots, 0, count);
        }
    }
}

impl<T: Copy, const K: u8, const N: usize, S> Drop for Batch<T, K, N, S> {
    fn drop(&mut self) {
        unsafe {
            let index = self.bytes.index();
            let count = owners::raw::Slot::release_span(&mut self.bytes);
            Slot::retire(self.slot, index, count);
        }
    }
}

impl<T: Copy, const K: u8, const N: usize> Batch<T, K, N> {
    pub fn try_append<S: ?Sized>(
        &mut self,
        position: T,
        value: &tagged::Record<View<'_, S>, K, N>,
    ) -> Result<(), Full> {
        let slot = unsafe { self.slot.as_mut() };
        let entries = unsafe { slice::from_raw_parts_mut(slot.entries.as_ptr(), slot.width.get()) };
        let len = slot.len;
        let entry = entries.get_mut(len).ok_or(Full::Records(slot.width))?;
        let start = self.bytes.len() as u32;
        self.bytes
            .try_append(value.as_slice())
            .map_err(Full::Bytes)?
            .commit();
        entry.write(Entry {
            position,
            start,
            end: self.bytes.len() as u32,
        });
        slot.len = len + 1;
        Ok(())
    }

    pub fn set_first(&mut self, position: T) {
        let first = unsafe { self.slot.as_ref() }
            .entries
            .cast::<Entry<T>>()
            .as_ptr();
        unsafe { (&raw mut (*first).position).write(position) };
    }

    pub fn freeze(self) -> Option<Batch<T, K, N, Frozen>> {
        if unsafe { self.slot.as_ref() }.len == 0 {
            return None;
        }
        let mut this = ManuallyDrop::new(self);
        let bytes = unsafe { ManuallyDrop::take(&mut this.bytes) };
        Some(Batch {
            slot: this.slot,
            bytes: ManuallyDrop::new(bytes.freeze()),
        })
    }
}

impl<T: Copy, const K: u8, const N: usize> Batch<T, K, N, Frozen> {
    pub fn iter(
        batch: Option<&Self>,
    ) -> impl ExactSizeIterator<Item = (T, tagged::Cursor<'_, K, N>)> {
        let (records, bytes) = match batch {
            Some(batch) => {
                let slot = unsafe { batch.slot.as_ref() };
                let records = unsafe {
                    slice::from_raw_parts(slot.entries.cast::<Entry<T>>().as_ptr(), slot.len)
                };
                (records, batch.bytes.as_slice())
            }
            None => (&[][..], &[][..]),
        };
        records.iter().map(move |record| {
            let cursor = unsafe {
                tagged::Cursor::new(bytes.get_unchecked(record.start as usize..record.end as usize))
            };
            (record.position, cursor)
        })
    }
}

const _: () = {
    assert!(size_of::<Slot<u64>>() == 3 * size_of::<usize>());
    assert!(size_of::<Entry<u64>>() == 4 * size_of::<u32>());
    assert!(size_of::<Option<Batch<u64, 1, 1, Frozen>>>() == 3 * size_of::<usize>());
};
