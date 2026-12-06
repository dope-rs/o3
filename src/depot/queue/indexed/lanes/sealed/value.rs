use std::{cell::UnsafeCell, mem};

use crate::{
    alloc::array,
    depot::{
        self,
        queue::{links, tagged},
    },
};

pub struct Value<T> {
    pub hook: tagged::raw::Hook,
    pub value: UnsafeCell<mem::MaybeUninit<T>>,
}

impl<T> Value<T> {
    pub fn vacant(index: links::Index) -> Self {
        Self {
            hook: tagged::raw::Hook::new(index),
            value: UnsafeCell::new(mem::MaybeUninit::uninit()),
        }
    }

    pub(in crate::depot::queue) fn initialize<C: depot::raw::Count, const N: usize>(
        mut block: array::raw::Block<
            mem::MaybeUninit<Self>,
            tagged::Domain<[links::raw::Chain; N], C>,
            [links::raw::Chain; N],
        >,
    ) -> array::raw::Block<Self, tagged::Domain<[links::raw::Chain; N], C>, [links::raw::Chain; N]>
    {
        for (offset, node) in block.iter_mut().enumerate() {
            // SAFETY: the admitted u32 extent excludes Index::END at every allocated offset.
            let index = unsafe { links::Index::new_usize(offset) };
            // SAFETY: this unpublished final row owns its hook; its payload is MaybeUninit<T>.
            unsafe { (&raw mut (*node.as_mut_ptr()).hook).write(tagged::raw::Hook::new(index)) };
        }
        // SAFETY: every hook is initialized; UnsafeCell<MaybeUninit<T>> needs no payload writes.
        unsafe { block.assume_init() }
    }
}
