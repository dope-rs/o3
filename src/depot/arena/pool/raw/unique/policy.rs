use crate::depot::arena::pool::{
    self,
    shared::{Initialized, Resident},
};

/// Retires this initialized uniquely held value before recycling its slot.
pub trait Policy<T> {
    fn retire(entry: pool::raw::Terminal<'_, T>);
}

impl<T> Policy<T> for () {
    fn retire(entry: pool::raw::Terminal<'_, T>) {
        pool::raw::Vacant::recycle(entry);
    }
}

impl<T> Policy<Resident<T>> for Initialized {
    fn retire(mut entry: pool::raw::Terminal<'_, Resident<T>>) {
        // SAFETY: this is the last owner; the value is destroyed before its slot is published.
        unsafe { entry.entry.as_mut().value.value.assume_init_drop() };
        pool::raw::Vacant::recycle(entry);
    }
}
