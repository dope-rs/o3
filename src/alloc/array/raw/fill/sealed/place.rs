use std::ptr;

use crate::alloc::array;

pub trait Place: Copy {
    type Item;

    fn add(slot: super::Position<'_, Self, array::raw::Vacant>) -> Self;

    fn write(slot: super::Position<'_, Self, array::raw::Vacant>, item: Self::Item);

    fn clear(prefix: super::Position<'_, Self>);
}

impl<T> Place for ptr::NonNull<T> {
    type Item = T;

    fn add(slot: super::Position<'_, Self, array::raw::Vacant>) -> Self {
        unsafe { slot.0.add(slot.1) }
    }

    fn write(slot: super::Position<'_, Self, array::raw::Vacant>, item: T) {
        unsafe { <Self as Place>::add(slot).write(item) };
    }

    fn clear(prefix: super::Position<'_, Self>) {
        let values = ptr::slice_from_raw_parts_mut(prefix.0.as_ptr(), prefix.1);
        unsafe { ptr::drop_in_place(values) };
    }
}

impl<A: Place, B: Place> Place for (A, B) {
    type Item = (A::Item, B::Item);

    fn add(slot: super::Position<'_, Self, array::raw::Vacant>) -> Self {
        let (a, b) = slot.split();
        (A::add(a), B::add(b))
    }

    fn write(slot: super::Position<'_, Self, array::raw::Vacant>, item: Self::Item) {
        let (a, b) = slot.split();
        A::write(a, item.0);
        B::write(b, item.1);
    }

    fn clear(prefix: super::Position<'_, Self>) {
        let (a, b) = prefix.split();
        A::clear(a);
        B::clear(b);
    }
}
