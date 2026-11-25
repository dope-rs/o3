use std::num::NonZero;

use segments::queue;

use crate::{
    buffer,
    buffer::{segments, write::consume},
};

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

impl<T: buffer::raw::Segment> Drain<'_, queue::Fifo<T>> {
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

impl<T: buffer::raw::Segment> Drain<'_, segments::Chain<T>> {
    pub fn commit(self) {
        use segments::{chain::edit, handles};

        let Some(mut amount) = NonZero::new(self.amount) else {
            return;
        };
        let sequence = self.target;
        // SAFETY: the admitted positive prefix retains this nonempty exclusive chain.
        let mut position = unsafe { sequence.key.occupied() };
        if let handles::Occupied::Multi(index) = position
            && amount.get()
                == unsafe { handles::descriptors(&sequence.handle).value(index) }
                    .totals
                    .len
        {
            drop(unsafe { sequence.detach(position) });
            return;
        }
        loop {
            match position {
                handles::Occupied::Single(index) => {
                    // SAFETY: the exclusive chain retains this unchanged single node.
                    let owner = unsafe { &mut *handles::nodes(&sequence.handle).value_ptr(index) };
                    match owner.tail(amount.get()) {
                        Some(tail) => tail.commit(),
                        None => drop(unsafe { sequence.unlink_one(index) }),
                    }
                    return;
                }
                handles::Occupied::Multi(index) => {
                    let mut multi = edit::Multi { sequence, index };
                    let (desc, owner) = multi.front();
                    if let Some(tail) = owner.tail(amount.get()) {
                        tail.commit();
                        desc.totals.len -= amount.get();
                        return;
                    }
                    let left = amount.get() - owner.len().get();
                    drop(multi.unlink::<false>());
                    let Some(left) = NonZero::new(left) else {
                        return;
                    };
                    amount = left;
                    // SAFETY: a positive remainder still belongs to this same chain.
                    position = unsafe { sequence.key.occupied() };
                }
            }
        }
    }
}

impl<T> AsRef<T> for Drain<'_, T> {
    fn as_ref(&self) -> &T {
        self.target
    }
}
