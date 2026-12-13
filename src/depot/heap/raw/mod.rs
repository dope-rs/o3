use std::cmp::Ordering;

use crate::depot::{capacity::Count, heap::sealed::sink};

mod capacity;
mod tie;
mod tied;
mod view;

pub use capacity::Capacity;
pub use tie::Tie;
pub use tied::Tied;
pub use view::View;

pub trait Source {
    type Rank<'a>: Copy + Ord
    where
        Self: 'a;

    fn len(&self) -> u32;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// # Safety
    /// `spot` is a member below `len`.
    unsafe fn rank(&self, spot: u32) -> Self::Rank<'_>;

    /// # Safety
    /// `from` is a member below `len` and `to` is the hole.
    unsafe fn shift(&self, from: u32, to: u32);

    /// # Safety
    /// `spot` is the hole, every spot above it on its root path is a member.
    unsafe fn rise<'a>(&'a self, mut spot: u32, rank: Self::Rank<'a>) -> u32 {
        while spot != 0 {
            let parent = (spot - 1) / 2;
            if unsafe { self.rank(parent) } <= rank {
                break;
            }
            unsafe { self.shift(parent, spot) };
            spot = parent;
        }
        spot
    }

    /// # Safety
    /// `spot` is the hole below `len`, every other spot below `len` is a member.
    unsafe fn sink<'a>(&'a self, spot: u32, rank: Self::Rank<'a>) -> u32 {
        unsafe { sink::<Self, Count>(self, spot, rank) }
    }

    /// # Safety
    /// `spot` is the only hole below `len`. `order` compares new and old priorities for the same key.
    unsafe fn repair<'a>(&'a self, spot: u32, rank: Self::Rank<'a>, order: Ordering) -> u32 {
        match order {
            Ordering::Less => unsafe { self.rise(spot, rank) },
            Ordering::Equal => spot,
            Ordering::Greater => unsafe { self.sink(spot, rank) },
        }
    }

    /// # Safety
    /// `spot` is the hole below `len`, every other spot below `len` is a member.
    unsafe fn settle<'a>(&'a self, spot: u32, rank: Self::Rank<'a>) -> u32 {
        let up = unsafe { self.rise(spot, rank) };
        if up == spot {
            unsafe { self.sink(spot, rank) }
        } else {
            up
        }
    }
}
