use crate::{
    alloc,
    buffer::{
        self,
        segments::queue::{Capacity, Cursor, Drain, Error, Slice},
        storage::NonEmpty,
        write::consume::{self, Consume},
    },
    depot::queue::ring,
    mem::Rejected,
};

/// One exact ring owning its initialized segments and their byte total.
pub struct Fifo<T> {
    pub(super) owners: ring::Fifo<NonEmpty<T>>,
    pub(super) len: u32,
    byte_capacity: u32,
}

impl<T> Fifo<T> {
    /// Allocates the complete owner ring. Successful construction makes every
    /// queue operation allocation-free.
    pub fn try_with(capacity: Capacity) -> Result<Self, alloc::Error> {
        Ok(Self {
            owners: ring::Fifo::try_new(capacity.segments())?,
            len: 0,
            byte_capacity: capacity.bytes().raw(),
        })
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub const fn len(&self) -> usize {
        self.len as usize
    }

    #[must_use]
    pub const fn spare_len(&self) -> usize {
        (self.byte_capacity - self.len) as usize
    }

    #[must_use]
    pub fn segments(&self) -> usize {
        self.owners.len()
    }

    /// Borrows the largest prefix within `max` from this unchanged queue.
    #[must_use]
    pub fn prefix(&self, max: usize) -> Slice<'_, T> {
        Slice {
            queue: self,
            start: 0,
            end: self.len().min(max) as u32,
        }
    }

    #[must_use]
    pub const fn cursor(&self) -> Cursor<'_, T> {
        Cursor::new(self)
    }
}

impl<T: buffer::raw::Segment> Fifo<T> {
    /// Appends without copying. Empty segments are discarded and every failed
    /// admission returns the original owner unchanged.
    pub fn try_push(&mut self, seg: T) -> Result<(), Rejected<T, Error>> {
        let Ok(seg) = NonEmpty::try_new(seg) else {
            return Ok(());
        };
        let size = seg.len();
        let spare = self.spare_len();
        if size.get() > spare {
            return Err(Rejected::new(
                seg.into_storage(),
                Error::Bytes {
                    requested: size,
                    available: spare,
                },
            ));
        }
        let vacant = match self.owners.try_vacant() {
            Ok(vacant) => vacant,
            Err(full) => {
                return Err(Rejected::new(
                    seg.into_storage(),
                    Error::Segments {
                        capacity: full.capacity(),
                    },
                ));
            }
        };
        let len = self.len + size.get() as u32;
        vacant.push_back(seg);
        self.len = len;
        Ok(())
    }
}

impl<T: buffer::raw::Segment> Consume for Fifo<T> {
    fn remaining(&self) -> usize {
        self.len as usize
    }

    fn try_consume(&mut self, amount: usize) -> Result<(), consume::Error> {
        Drain::try_new(self, amount)?.commit();
        Ok(())
    }

    fn consume_max(&mut self, max: usize) -> usize {
        let amount = max.min(self.len());
        Drain {
            target: self,
            amount: amount as u32,
        }
        .commit();
        amount
    }
}
