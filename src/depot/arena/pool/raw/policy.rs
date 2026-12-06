use crate::depot::arena::pool::{self, shared};

/// Retires this initialized uniquely held value before recycling its slot.
/// # Safety
/// Retiring must consume the exact terminal owner once, end all value loans, and recycle only its own slot after completing the value cleanup.
pub unsafe trait Policy<T, C> {
    fn retire(entry: pool::raw::Terminal<'_, T, C>);
}

unsafe impl<T, C> Policy<T, C> for () {
    fn retire(entry: pool::raw::Terminal<'_, T, C>) {
        entry.recycle();
    }
}

// SAFETY: the terminal owns the initialized value after the final counted or unique release.
unsafe impl<T> Policy<shared::Resident<T>, ()> for shared::Initialized {
    fn retire(mut entry: pool::raw::Terminal<'_, shared::Resident<T>>) {
        // SAFETY: this is the last owner; the value is destroyed before its slot is published.
        unsafe { entry.entry.as_mut().value.value.assume_init_drop() };
        entry.recycle();
    }
}
