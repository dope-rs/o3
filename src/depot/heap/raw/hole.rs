use std::cmp;

use crate::depot::heap;

pub(in crate::depot) struct Hole<'a, S: heap::raw::Source, T = usize> {
    pub(in crate::depot) owner: &'a mut S,
    pub(in crate::depot) value: T,
    pub(in crate::depot) position: usize,
}

pub(in crate::depot) trait Candidate<S: heap::raw::Source> {
    unsafe fn compare(&self, owner: &S, position: usize) -> cmp::Ordering;
}

impl<S: heap::raw::Source> Candidate<S> for &S::Value {
    unsafe fn compare(&self, owner: &S, position: usize) -> cmp::Ordering {
        unsafe { owner.compare(position, self) }
    }
}

impl<S: heap::raw::Source> Candidate<S> for usize {
    unsafe fn compare(&self, owner: &S, position: usize) -> cmp::Ordering {
        unsafe { owner.compare_at(*self, position) }
    }
}

impl<S: heap::raw::Source, T: Candidate<S>> Hole<'_, S, T> {
    pub(in crate::depot::heap) unsafe fn shift(&mut self, source: usize) {
        unsafe { self.owner.shift(source, self.position) };
        self.position = source;
    }

    pub(in crate::depot::heap) unsafe fn up(&mut self) {
        while self.position != 0 {
            let parent = (self.position - 1) / 2;
            if !unsafe { self.value.compare(self.owner, parent) }.is_lt() {
                break;
            }
            unsafe { self.shift(parent) };
        }
    }

    pub(in crate::depot::heap) unsafe fn down(&mut self, len: usize) {
        while len >= 2 && self.position <= (len - 2) / 2 {
            let left = self.position * 2 + 1;
            let right = left + 1;
            let child = left
                + usize::from(right < len && unsafe { self.owner.compare_at(right, left) }.is_lt());
            if !unsafe { self.value.compare(self.owner, child) }.is_gt() {
                break;
            }
            unsafe { self.shift(child) };
        }
    }

    pub(in crate::depot::heap) unsafe fn repair(&mut self, len: usize) {
        if self.position != 0 {
            let parent = (self.position - 1) / 2;
            if unsafe { self.value.compare(self.owner, parent) }.is_lt() {
                unsafe {
                    self.shift(parent);
                    self.up();
                }
                return;
            }
        }
        unsafe { self.down(len) };
    }
}
