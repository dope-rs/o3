use std::cell::Cell;

use crate::depot::{array::Index, queue::links};

pub struct Node<V, const N: usize> {
    pub(in crate::depot) lane: Cell<Option<Index<N>>>,
    pub(in crate::depot) hook: links::Hook,
    pub(in crate::depot) value: V,
}
