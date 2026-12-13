use std::mem;

use crate::depot::{self, queue::indexed::fifo};

impl<T, P, const N: usize, C: depot::raw::ChainCount> Drop for fifo::raw::Store<T, P, N, C> {
    fn drop(&mut self) {
        if !mem::needs_drop::<T>() {
            return;
        }
        for (plane, chain) in self.block.state().iter().enumerate() {
            let mut head = chain.first();
            while let Some(index) = head {
                // SAFETY: each live hook names one initialized payload in this exact plane.
                let node = unsafe { self.block.get_unchecked(index.get()) };
                head = node.hooks[plane].next_index();
                unsafe { (*node.values[plane].as_ptr()).assume_init_drop() };
            }
        }
    }
}
