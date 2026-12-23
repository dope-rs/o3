use crate::proof::{self, range};
use std::marker;

/// as many `T` as one piece of memory may hold
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Reach<T>(marker::PhantomData<T>);

impl<T> proof::Decree for Reach<T> {}

impl<T> Reach<T> {
    pub(crate) const fn items(source: &[T]) -> range::Fitted<usize, Self> {
        range::Fitted {
            value: source.len(),
            _clause: marker::PhantomData,
        }
    }
}

impl<T> range::Clause for Reach<T> {
    const LOW: u64 = 0;
    const HIGH: u64 = match size_of::<T>() {
        0 => usize::MAX as u64,
        stride => (isize::MAX as usize / stride) as u64,
    };
}

impl Reach<u8> {
    pub const fn bytes<T>(input: &[T]) -> range::Fitted<usize, Self> {
        range::Fitted {
            value: size_of_val(input),
            _clause: marker::PhantomData,
        }
    }
}
