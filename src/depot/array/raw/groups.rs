use std::{cell::UnsafeCell, num::NonZero, ops::Range};

use crate::{alloc::array, depot::capacity::Count};

pub struct Groups<T: Copy> {
    storage: UnsafeCell<Storage<T>>,
}

struct Storage<T> {
    values: array::raw::Block<T, Count>,
    groups: [Option<Span>; 256],
    mapped: u32,
    allocated: u32,
}

#[derive(Clone, Copy)]
struct Span {
    start: u32,
    len: NonZero<u32>,
}

impl Span {
    fn range(self) -> Range<u32> {
        self.start..self.start + self.len.get()
    }
}

impl<T: Copy> Groups<T> {
    pub const fn new(values: array::raw::Block<T, Count>) -> Self {
        Self {
            storage: UnsafeCell::new(Storage {
                values,
                groups: [None; 256],
                mapped: 0,
                allocated: 0,
            }),
        }
    }

    const fn view(&self) -> &Storage<T> {
        unsafe { &*self.storage.get() }
    }

    pub const fn capacity(&self) -> Count {
        *self.view().values.extent()
    }

    pub const fn counts(&self) -> (u32, u32) {
        let table = self.view();
        (table.mapped, table.allocated - table.mapped)
    }

    pub fn get(&self, key: u8, local: u32) -> Option<T> {
        let table = self.view();
        let span = table.groups[key as usize]?;
        if local >= span.len.get() {
            return None;
        }
        let at = (span.start + local) as usize;
        Some(unsafe { *table.values.get_unchecked(at) })
    }

    fn copies(&self, span: Span) -> impl DoubleEndedIterator<Item = T> + '_ {
        span.range()
            .map(|at| unsafe { *self.view().values.get_unchecked(at as usize) })
    }

    pub fn entries(&self, key: u8) -> Option<impl Iterator<Item = T> + '_> {
        let span = self.view().groups[key as usize]?;
        Some(self.copies(span))
    }

    pub fn reserve(&self) -> Option<T> {
        let table = unsafe { &mut *self.storage.get() };
        let value = *table.values.get(table.allocated as usize)?;
        table.allocated += 1;
        Some(value)
    }

    pub fn try_restore(&self, value: T) -> Result<(), T> {
        let table = unsafe { &mut *self.storage.get() };
        if table.allocated == table.mapped {
            return Err(value);
        }
        table.allocated -= 1;
        let at = table.allocated as usize;
        unsafe { *table.values.get_unchecked_mut(at) = value };
        Ok(())
    }

    pub fn try_insert(
        &self,
        key: u8,
        len: NonZero<u32>,
    ) -> Result<impl Iterator<Item = T> + '_, super::GroupError> {
        let table = unsafe { &mut *self.storage.get() };
        let entry = &mut table.groups[key as usize];
        if entry.is_some() {
            return Err(super::GroupError::Occupied);
        }
        let avail = table.values.extent().raw() - table.allocated;
        if len.get() > avail {
            return Err(super::GroupError::Capacity { available: avail });
        }
        let span = Span {
            start: table.mapped,
            len,
        };
        let from = table.allocated as usize;
        table.allocated += len.get();
        table.mapped += len.get();
        if from != span.start as usize {
            table
                .values
                .copy_within(from..table.allocated as usize, span.start as usize);
        }
        *entry = Some(span);
        Ok(self.copies(span))
    }

    pub fn remove(&self, key: u8) -> Option<impl Iterator<Item = T> + '_> {
        let table = unsafe { &mut *self.storage.get() };
        let span = table.groups[key as usize].take()?;
        let end = table.mapped;
        if span.range().end < end {
            table.values[span.start as usize..end as usize].rotate_left(span.len.get() as usize);
            for moved in table.groups.iter_mut().flatten() {
                if moved.start > span.start {
                    moved.start -= span.len.get();
                }
            }
        }
        table.mapped -= span.len.get();
        table.values[table.mapped as usize..end as usize].reverse();
        let freed = Span {
            start: table.mapped,
            len: span.len,
        };
        Some(self.copies(freed).rev())
    }
}

const _: () = {
    assert!(size_of::<Span>() == 2 * size_of::<u32>());
    assert!(size_of::<Option<Span>>() == size_of::<Span>());
};
