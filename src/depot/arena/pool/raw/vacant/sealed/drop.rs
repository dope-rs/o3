use std::mem;

use crate::depot::arena::pool;

impl<T> Drop for pool::raw::Vacant<'_, T> {
    fn drop(&mut self) {
        let next = self.owner.free.replace(self.entry.as_ptr());
        unsafe { self.entry.as_ref() }
            .state
            .set(mem::MaybeUninit::new(next.cast()));
    }
}
