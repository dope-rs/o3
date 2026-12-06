use std::{cell, mem};

use crate::{
    alloc::array,
    depot::{self, capacity, queue::links},
};

pub(in crate::depot::queue::indexed::fifo::store) struct Node<T, P, const N: usize> {
    pub(in crate::depot::queue::indexed::fifo::store) state: P,
    pub(in crate::depot::queue::indexed::fifo::store) values: [cell::Cell<mem::MaybeUninit<T>>; N],
    pub(in crate::depot::queue::indexed::fifo::store) hooks: [links::Hook; N],
}

impl<T, P, const N: usize> Node<T, P, N> {
    pub(in crate::depot::queue::indexed::fifo::store) fn drop_values<C: depot::raw::ChainCount>(
        block: &mut array::raw::Block<Self, capacity::Count, [links::raw::Chain<C>; N]>,
    ) {
        for (plane, chain) in block.state().iter().enumerate() {
            let mut head = chain.first();
            while let Some(index) = head {
                // SAFETY: each live hook names one initialized payload in this exact plane.
                let node = unsafe { block.get_unchecked(index.get()) };
                head = node.hooks[plane].next_index();
                unsafe { (*node.values[plane].as_ptr()).assume_init_drop() };
            }
        }
    }
}
