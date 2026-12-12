use std::ptr;

pub trait Place: Copy {
    type Item;

    unsafe fn add(self, count: usize) -> Self;

    unsafe fn write(self, index: usize, item: Self::Item);

    unsafe fn clear(self, len: usize);
}

impl<T> Place for ptr::NonNull<T> {
    type Item = T;

    unsafe fn add(self, count: usize) -> Self {
        unsafe { ptr::NonNull::add(self, count) }
    }

    unsafe fn write(self, index: usize, item: T) {
        unsafe { self.add(index).write(item) };
    }

    unsafe fn clear(self, len: usize) {
        unsafe { ptr::drop_in_place(ptr::slice_from_raw_parts_mut(self.as_ptr(), len)) };
    }
}

impl<A: Place, B: Place> Place for (A, B) {
    type Item = (A::Item, B::Item);

    unsafe fn add(self, count: usize) -> Self {
        unsafe { (self.0.add(count), self.1.add(count)) }
    }

    unsafe fn write(self, index: usize, item: Self::Item) {
        unsafe {
            self.0.write(index, item.0);
            self.1.write(index, item.1);
        }
    }

    unsafe fn clear(self, len: usize) {
        unsafe {
            self.0.clear(len);
            self.1.clear(len);
        }
    }
}
