use crate::buffer::{
    bytes::bounded,
    pool::pattern::{Bound, sealed::append},
    write,
};
use std::marker::PhantomData;

pub struct Field<'a, 's, B>(
    pub(super) &'a mut write::raw::Spare<'s>,
    pub(super) PhantomData<fn(B) -> B>,
);

impl<'a, 's, B: Bound> Field<'a, 's, B> {
    pub fn narrow<T: Bound>(self) -> Field<'a, 's, T> {
        const { assert!(T::MAX <= B::MAX) };
        Field(self.0, PhantomData)
    }

    pub fn split<H: Bound, T: Bound>(
        self,
        first: impl FnOnce(Field<'_, 's, H>),
    ) -> Field<'a, 's, T> {
        const { assert!(H::MAX.saturating_add(T::MAX) <= B::MAX) };
        first(Field(self.0, PhantomData));
        Field(self.0, PhantomData)
    }

    pub fn write<const N: usize>(self, bytes: bounded::Value<&[u8], N>) {
        const { assert!(N.saturating_add(4) <= B::MAX) };
        let bytes = bytes.as_slice();
        let length = (bytes.len() as u32).to_be_bytes();
        append(self.0, &length);
        append(self.0, bytes);
    }
}
