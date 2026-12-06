use std::{cmp, ptr};

use crate::{alloc, depot::heap};

/// # Safety
/// Preserve the caller-admitted initialized prefix, reverse map and ordering domain.
/// Comparisons preserve storage and membership; mutations never expose or reenter a hole.
pub unsafe trait Source: Sized {
    type Value;

    fn len(&self) -> u32;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// # Safety
    /// Restore the initialized prefix and reverse map before releasing this loan.
    unsafe fn len_mut(&mut self) -> &mut u32;

    /// # Safety
    /// The position is initialized and value belongs to this same ordering domain.
    unsafe fn compare(&self, position: usize, value: &Self::Value) -> cmp::Ordering;

    /// # Safety
    /// The position is initialized and value preserves its encoded identity.
    unsafe fn direction(&self, position: usize, value: &Self::Value) -> cmp::Ordering {
        unsafe { self.compare(position, value) }
    }

    /// # Safety
    /// Both positions are initialized in this unchanged owner.
    unsafe fn compare_at(&self, left: usize, right: usize) -> cmp::Ordering;

    /// # Safety
    /// This initialized position is transferred once; REMOVE ends its membership.
    unsafe fn read<const REMOVE: bool>(&mut self, position: usize) -> Self::Value;

    /// # Safety
    /// Source is initialized, target is the distinct hole, and both belong to this owner.
    unsafe fn shift(&mut self, source: usize, target: usize);

    /// # Safety
    /// The target is this owner's final hole. Without PLACE its identity is unchanged.
    unsafe fn write<const PLACE: bool>(&mut self, position: usize, value: Self::Value);

    /// # Safety
    /// The caller retains this root's initialized-prefix/reverse-map bijection.
    /// It admits the absent value and one spare position below u32::MAX.
    unsafe fn append(&mut self, value: Self::Value) -> usize {
        let owner = self;
        let position = owner.len() as usize;
        unsafe { *owner.len_mut() = position as u32 + 1 };
        let mut hole = heap::raw::Hole {
            owner,
            value,
            position,
        };
        unsafe { hole.up(|owner, position, value| owner.compare(position, value)) };
        let position = hole.position;
        unsafe { hole.commit::<true>() };
        position
    }

    /// # Safety
    /// Retain this initialized member and the prefix/reverse-map bijection.
    /// Preserve its reverse-map entry; UPDATE also preserves encoded identity and ancillary records.
    unsafe fn replace<const UPDATE: bool>(
        &mut self,
        position: usize,
        value: Self::Value,
    ) -> (usize, Self::Value) {
        let owner = self;
        let order = if UPDATE {
            unsafe { owner.direction(position, &value) }
        } else {
            cmp::Ordering::Equal
        };
        let old = unsafe { owner.read::<false>(position) };
        let len = owner.len() as usize;
        let mut hole = heap::raw::Hole {
            owner,
            value,
            position,
        };
        if UPDATE {
            match order {
                cmp::Ordering::Less => unsafe {
                    hole.up(|owner, position, value| owner.compare(position, value))
                },
                cmp::Ordering::Greater => unsafe {
                    hole.down(len, |owner, position, value| owner.compare(position, value))
                },
                cmp::Ordering::Equal => {}
            }
        } else {
            unsafe { hole.repair(len, |owner, position, value| owner.compare(position, value)) };
        }
        let end = hole.position;
        if !UPDATE || end != position {
            unsafe { hole.commit::<true>() };
        } else {
            unsafe { hole.commit::<false>() };
        }
        (end, old)
    }

    /// # Safety
    /// The caller retains this root's initialized-prefix/reverse-map bijection and
    /// this position is its initialized heap member.
    unsafe fn remove(&mut self, position: usize) -> Self::Value {
        let owner = self;
        let tail = (owner.len() - 1) as usize;
        let value = unsafe { owner.read::<true>(position) };
        if position == tail {
            unsafe { *owner.len_mut() = tail as u32 };
            return value;
        }
        let mut hole = heap::raw::Hole {
            owner,
            value,
            position,
        };
        // SAFETY: the tail stays initialized outside the active tree until its final move.
        unsafe {
            hole.repair(tail, |owner, position, _| owner.compare_at(tail, position));
            hole.shift(tail);
            *hole.owner.len_mut() = tail as u32;
        }
        hole.value
    }
}

// SAFETY: the final owner retains the admitted dense prefix and reverse map together.
unsafe impl<K: crate::depot::raw::Address, P: Ord, R, C: alloc::raw::Extent, X, const INDEXED: bool>
    Source for alloc::raw::Block<heap::raw::Capacity<(K, P), u32, R, C, INDEXED>, u32, X>
{
    type Value = (K, P);

    fn len(&self) -> u32 {
        self.state
    }

    unsafe fn len_mut(&mut self) -> &mut u32 {
        &mut self.state
    }

    unsafe fn compare(&self, position: usize, value: &Self::Value) -> cmp::Ordering {
        let other = unsafe { self.heap_value(position) };
        match value.1.cmp(&other.1) {
            cmp::Ordering::Equal if INDEXED => value.0.index().cmp(&other.0.index()),
            order => order,
        }
    }

    unsafe fn direction(&self, position: usize, value: &Self::Value) -> cmp::Ordering {
        let other = unsafe { self.heap_value(position) };
        value.1.cmp(&other.1)
    }

    unsafe fn compare_at(&self, left: usize, right: usize) -> cmp::Ordering {
        let left = unsafe { self.heap_value(left) };
        unsafe { self.compare(right, left) }
    }

    unsafe fn read<const REMOVE: bool>(&mut self, position: usize) -> Self::Value {
        let (_, values, reverse) = self.parts_mut();
        let value = unsafe { values.get_unchecked_mut(position) };
        if REMOVE {
            let index = unsafe { value.assume_init_ref() }.0;
            unsafe { *reverse.get_unchecked_mut(index.index()) = u32::MAX };
        }
        unsafe { value.assume_init_read() }
    }

    unsafe fn shift(&mut self, source: usize, target: usize) {
        let (_, values, reverse) = self.parts_mut();
        let [to, from] = unsafe { values.get_disjoint_unchecked_mut([target, source]) };
        let value = unsafe { from.assume_init_ref() };
        unsafe {
            *reverse.get_unchecked_mut(value.0.index()) = target as u32;
            ptr::copy_nonoverlapping(value, to.as_mut_ptr(), 1);
        }
    }

    unsafe fn write<const PLACE: bool>(&mut self, position: usize, value: Self::Value) {
        let (_, values, reverse) = self.parts_mut();
        if PLACE {
            unsafe { *reverse.get_unchecked_mut(value.0.index()) = position as u32 };
        }
        unsafe { values.get_unchecked_mut(position) }.write(value);
    }
}
