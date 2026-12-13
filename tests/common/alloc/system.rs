//! Observes the layouts and fallible allocation paths implemented by o3.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    array,
    cell::Cell,
    ptr,
};

use o3::base::marker::ThreadBound;

thread_local! {
    static COUNTS: Cell<[usize; 4]> = const { Cell::new([0; 4]) };
    static REALLOCATIONS: Cell<usize> = const { Cell::new(0) };
    static FAIL: Cell<Option<usize>> = const { Cell::new(None) };
}

pub struct Tracker;

#[derive(Debug, Default, PartialEq)]
pub struct Activity {
    pub allocations: usize,
    pub allocated_bytes: usize,
    pub deallocations: usize,
    pub deallocated_bytes: usize,
}

impl Activity {
    #[track_caller]
    pub fn assert_idle(&self) {
        assert_eq!(*self, Self::default());
    }
}

pub struct Measurement([usize; 4], ThreadBound);

impl Measurement {
    #[track_caller]
    pub fn assert_freed(self, count: usize, bytes: usize) {
        assert_eq!(self.delta(), [0, 0, count, bytes]);
    }

    pub fn finish(self) -> Activity {
        let [a, ab, d, db] = self.delta();
        Activity {
            allocations: a,
            allocated_bytes: ab,
            deallocations: d,
            deallocated_bytes: db,
        }
    }

    fn delta(self) -> [usize; 4] {
        let counts = COUNTS.get();
        array::from_fn(|index| counts[index].wrapping_sub(self.0[index]))
    }
}

impl Tracker {
    pub fn begin() -> Measurement {
        Measurement(COUNTS.get(), ThreadBound::NEW)
    }

    pub fn measure<T>(run: impl FnOnce() -> T) -> (T, [usize; 4]) {
        let before = Self::begin();
        (run(), before.delta())
    }

    #[track_caller]
    pub fn assert_idle<T>(run: impl FnOnce() -> T) -> T {
        let (value, activity) = Self::activity(run);
        activity.assert_idle();
        value
    }

    pub fn activity<T>(run: impl FnOnce() -> T) -> (T, Activity) {
        let before = Self::begin();
        (run(), before.finish())
    }

    pub fn count<T>(run: impl FnOnce() -> T) -> (T, usize) {
        let (value, counts) = Self::measure(run);
        (value, counts[0])
    }

    pub fn counts<T>(run: impl FnOnce() -> T) -> (T, [usize; 2]) {
        let (value, counts) = Self::measure(run);
        (value, [counts[0], counts[2]])
    }

    pub fn usage<T>(run: impl FnOnce() -> T) -> (T, (usize, usize)) {
        let (value, counts) = Self::measure(run);
        (value, (counts[0], counts[1]))
    }

    pub fn resizes<T>(run: impl FnOnce() -> T) -> (T, usize) {
        let before = REALLOCATIONS.get();
        let value = run();
        (value, REALLOCATIONS.get().wrapping_sub(before))
    }

    pub fn fail_after<T>(allowed: usize, run: impl FnOnce() -> T) -> T {
        let previous = FAIL.replace(Some(allowed));
        let value = run();
        FAIL.set(previous);
        value
    }

    fn is_rejected() -> bool {
        FAIL.with(|fail| {
            let Some(left) = fail.get() else {
                return false;
            };
            fail.set(left.checked_sub(1));
            left == 0
        })
    }

    fn record(new: Option<usize>, old: Option<usize>) {
        COUNTS.with(|counts| {
            let mut values = counts.get();
            for (offset, bytes) in [(0, new), (2, old)] {
                if let Some(bytes) = bytes {
                    values[offset] = values[offset].wrapping_add(1);
                    values[offset + 1] = values[offset + 1].wrapping_add(bytes);
                }
            }
            counts.set(values);
        });
    }
}

// SAFETY: requests and pointers are forwarded unchanged to System. Thread-local
// observation never touches allocated memory.
unsafe impl GlobalAlloc for Tracker {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if Self::is_rejected() {
            return ptr::null_mut();
        }
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            Self::record(Some(layout.size()), None);
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if Self::is_rejected() {
            return ptr::null_mut();
        }
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            Self::record(Some(layout.size()), None);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) };
        Self::record(None, Some(layout.size()));
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if Self::is_rejected() {
            return ptr::null_mut();
        }
        let resized = unsafe { System.realloc(pointer, layout, size) };
        if !resized.is_null() {
            REALLOCATIONS.with(|count| count.set(count.get().wrapping_add(1)));
            Self::record(Some(size), Some(layout.size()));
        }
        resized
    }
}
