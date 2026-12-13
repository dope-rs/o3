use std::ptr;

use crate::mem::slot::{Occupied, Tagged};

pub trait Lend<T> {
    type View<'a>
    where
        T: 'a;
    type Error;

    fn try_view(value: &T) -> Result<Self::View<'_>, Self::Error>;

    fn try_lend(slot: Occupied<'_, T, (), Tagged>) -> Result<Self::View<'_>, Self::Error> {
        let item = ptr::from_ref(slot.get());
        let view = Self::try_view(unsafe { &*item });
        if view.is_err() {
            *slot.value.into_inner() = None;
        }
        view
    }
}
