use std::cmp;

use crate::depot::heap;

pub(in crate::depot) struct Hole<'a, S: heap::raw::Source> {
    pub(in crate::depot) owner: &'a mut S,
    pub(in crate::depot) value: S::Value,
    pub(in crate::depot) position: usize,
}

impl<S: heap::raw::Source> Hole<'_, S> {
    pub(in crate::depot) unsafe fn commit<const PLACE: bool>(self) {
        unsafe { self.owner.write::<PLACE>(self.position, self.value) };
    }

    pub(in crate::depot::heap) unsafe fn shift(&mut self, source: usize) {
        unsafe { self.owner.shift(source, self.position) };
        self.position = source;
    }

    /// TAIL selects the initialized tail at `len`; otherwise the hole owns the candidate.
    unsafe fn compare<const TAIL: bool>(&self, len: usize, position: usize) -> cmp::Ordering {
        if TAIL {
            unsafe { self.owner.compare_at(len, position) }
        } else {
            unsafe { self.owner.compare(position, &self.value) }
        }
    }

    pub(in crate::depot::heap) unsafe fn up<const TAIL: bool>(&mut self, len: usize) {
        while self.position != 0 {
            let parent = (self.position - 1) / 2;
            if !unsafe { self.compare::<TAIL>(len, parent) }.is_lt() {
                break;
            }
            unsafe { self.shift(parent) };
        }
    }

    pub(in crate::depot::heap) unsafe fn down<const TAIL: bool>(&mut self, len: usize) {
        while len >= 2 && self.position <= (len - 2) / 2 {
            let left = self.position * 2 + 1;
            let right = left + 1;
            let child = left
                + usize::from(right < len && unsafe { self.owner.compare_at(right, left) }.is_lt());
            if !unsafe { self.compare::<TAIL>(len, child) }.is_gt() {
                break;
            }
            unsafe { self.shift(child) };
        }
    }

    pub(in crate::depot::heap) unsafe fn repair<const TAIL: bool>(&mut self, len: usize) {
        if self.position != 0 {
            let parent = (self.position - 1) / 2;
            if unsafe { self.compare::<TAIL>(len, parent) }.is_lt() {
                unsafe {
                    self.shift(parent);
                    self.up::<TAIL>(len);
                }
                return;
            }
        }
        unsafe { self.down::<TAIL>(len) };
    }
}
