use std::num::NonZero;

use crate::{
    buffer::{
        self,
        segments::queue::{Fifo, Iter},
        write::consume,
    },
    depot::queue::ring,
};

/// A validated prefix retaining its exclusive owner through inspection and commit.
#[must_use]
pub struct Drain<'a, T> {
    pub(in crate::buffer::segments::queue) target: &'a mut Fifo<T>,
    pub(in crate::buffer::segments::queue) amount: u32,
}

impl<'a, T: buffer::raw::Retained> Drain<'a, T> {
    pub fn try_new(target: &'a mut Fifo<T>, amount: usize) -> Result<Self, consume::Error> {
        consume::Error::check(amount, target.len())?;
        Ok(Self {
            target,
            amount: amount as u32,
        })
    }

    pub fn fragments(&self) -> Iter<'_, T> {
        Iter::new(self.target.cursor(), 0, self.amount)
    }

    pub fn commit(self) {
        let queue = self.target;
        queue.len -= self.amount;
        let mut left = NonZero::new(self.amount as usize);
        while let Some(amount) = left {
            // SAFETY: Drain retains the admitted byte prefix and exclusive
            // owner. Positive remaining bytes prove this initialized front.
            let mut front = unsafe { ring::raw::Front::new(&mut queue.owners) };
            let Some(rest) = front.get_mut().tail(amount.get()) else {
                break;
            };
            left = NonZero::new(rest);
            front.discard();
        }
    }
}
