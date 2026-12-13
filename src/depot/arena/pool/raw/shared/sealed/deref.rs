use std::ops;

use crate::depot::arena::pool;

impl<T> ops::Deref for pool::raw::Shared<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        Self::value(&self.entry)
    }
}
