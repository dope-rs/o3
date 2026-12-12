use crate::depot::arena::pool::{self, shared};

/// Retires this initialized uniquely held value before recycling its slot.
pub trait Policy<T> {
    fn retire(entry: pool::raw::Terminal<'_, T>);
}

impl<T> Policy<T> for () {
    fn retire(entry: pool::raw::Terminal<'_, T>) {
        entry.recycle();
    }
}

impl<T> Policy<shared::Resident<T>> for shared::Initialized {
    fn retire(mut entry: pool::raw::Terminal<'_, shared::Resident<T>>) {
        // SAFETY: this is the last owner; the value is destroyed before its slot is published.
        unsafe { entry.entry.as_mut().value.value.assume_init_drop() };
        entry.recycle();
    }
}
