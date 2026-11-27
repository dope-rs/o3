use std::{mem, num::NonZero, ops};

use segments::queue;

use crate::{
    buffer,
    buffer::{
        segments,
        storage::NonEmpty,
        write::{consume, consume::Consume},
    },
    depot::queue::ring,
};

/// One exact ring owning its initialized segments and their byte total.
pub struct Fifo<T> {
    pub(in crate::buffer::segments) owners: ring::Fifo<NonEmpty<T>>,
    pub(in crate::buffer::segments) len: u32,
    byte_capacity: u32,
}

impl<T> Fifo<T> {
    /// Allocates the complete owner ring. Successful construction makes every
    /// queue operation allocation-free.
    pub fn try_with(capacity: queue::Capacity) -> Result<Self, crate::alloc::Error> {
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

    #[must_use]
    pub fn get(&self, range: ops::Range<usize>) -> Option<queue::Slice<'_, T>> {
        queue::Slice::all(self).get(range)
    }

    /// Borrows the largest prefix within `max` from this unchanged queue.
    #[must_use]
    pub fn prefix(&self, max: usize) -> queue::Slice<'_, T> {
        let mut prefix = queue::Slice::all(self);
        prefix.end = self.len().min(max) as u32;
        prefix
    }

    #[must_use]
    pub fn cursor(&self) -> queue::Cursor<'_, T> {
        queue::Cursor::new(self)
    }

    pub(in crate::buffer) const fn fragments(&self) -> queue::Iter<'_, T> {
        queue::Iter::new(queue::Slice::all(self))
    }

    pub(in crate::buffer::segments::queue) fn as_slices(&self) -> (&[NonEmpty<T>], &[NonEmpty<T>]) {
        self.owners.as_slices()
    }

    pub(in crate::buffer::segments::queue) fn entries(&self) -> impl Iterator<Item = &NonEmpty<T>> {
        (&self.owners).into_iter()
    }
}

impl<T: buffer::raw::Segment> Fifo<T> {
    /// Appends without copying. Empty segments are discarded and every failed
    /// admission returns the original owner unchanged.
    pub fn try_push(&mut self, seg: T) -> Result<(), crate::mem::Rejected<T, queue::Error>> {
        let Ok(seg) = NonEmpty::try_new(seg) else {
            return Ok(());
        };
        let size = seg.len();
        if size.get() > self.spare_len() {
            return Err(crate::mem::Rejected::new(
                seg.into_storage(),
                queue::Error::Bytes {
                    requested: size,
                    available: self.spare_len(),
                },
            ));
        }
        let capacity = self.owners.capacity();
        let Some(vacant) = self.owners.vacant() else {
            return Err(crate::mem::Rejected::new(
                seg.into_storage(),
                queue::Error::Segments { capacity },
            ));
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
        let amount = max.min(self.len as usize);
        Drain {
            target: self,
            amount,
        }
        .commit();
        amount
    }
}

/// A validated prefix retaining its exclusive owner through inspection and commit.
#[must_use]
pub struct Drain<'a, T> {
    pub(in crate::buffer::segments) target: &'a mut T,
    pub(in crate::buffer::segments) amount: usize,
}

impl<'a, T: consume::Consume> Drain<'a, T> {
    pub fn try_new(target: &'a mut T, amount: usize) -> Result<Self, consume::Error> {
        consume::Error::check(amount, target.remaining())?;
        Ok(Self { target, amount })
    }
}

impl<T: buffer::raw::Segment> Drain<'_, Fifo<T>> {
    pub fn commit(self) {
        let queue = self.target;
        queue.len -= self.amount as u32;
        let mut left = NonZero::new(self.amount);
        while let Some(amount) = left {
            // SAFETY: Drain retains the admitted byte prefix and exclusive
            // owner. Positive remaining bytes prove this initialized front.
            let mut front = unsafe { crate::depot::raw::RingEdit::front_raw(&mut queue.owners) };
            let len = front.get().len();
            if let Some(tail) = front.get_mut().tail(amount.get()) {
                tail.commit();
                return;
            }
            left = NonZero::new(amount.get() - len.get());
            front.discard();
        }
    }
}

impl<T> AsRef<T> for Drain<'_, T> {
    fn as_ref(&self) -> &T {
        self.target
    }
}

const _: () = {
    assert!(mem::size_of::<Fifo<u64>>() == 4 * mem::size_of::<u64>());
    assert!(mem::size_of::<Option<Fifo<u64>>>() == mem::size_of::<Fifo<u64>>());
};
