//! Fixed-capacity locally shared immutable-value pool.

use std::{cell, mem};

use crate::depot::arena::pool::{self, recycle};

#[derive(Debug)]
pub struct Resident<T> {
    pub(in crate::depot) references: crate::mem::raw::Count,
    pub(super) value: cell::UnsafeCell<mem::MaybeUninit<T>>,
}

#[derive(Debug)]
pub struct Initialized;

impl<T> Default for Resident<T> {
    fn default() -> Self {
        Self {
            references: crate::mem::raw::Count::empty(),
            value: cell::UnsafeCell::new(mem::MaybeUninit::uninit()),
        }
    }
}

const _: () = {
    assert!(mem::size_of::<recycle::Store<Resident<()>>>() == mem::size_of::<usize>());
    assert!(mem::size_of::<&'static recycle::Header<Resident<()>>>() == mem::size_of::<usize>());
    assert!(
        mem::size_of::<Option<&'static recycle::Header<Resident<()>>>>() == mem::size_of::<usize>()
    );
    assert!(
        mem::size_of::<pool::raw::Vacant<'static, Resident<()>>>() == 2 * mem::size_of::<usize>()
    );
    assert!(
        mem::size_of::<Option<pool::raw::Vacant<'static, Resident<()>>>>()
            == 2 * mem::size_of::<usize>()
    );
    assert!(mem::size_of::<pool::raw::Unique<'static, Resident<()>>>() == mem::size_of::<usize>());
    assert!(
        mem::size_of::<pool::raw::Unique<'static, Resident<()>, (), Initialized>>()
            == mem::size_of::<usize>()
    );
    assert!(
        mem::size_of::<Option<pool::raw::Unique<'static, Resident<()>, (), Initialized>>>()
            == mem::size_of::<usize>()
    );
    assert!(mem::size_of::<pool::raw::Shared<'static, ()>>() == mem::size_of::<usize>());
    assert!(mem::size_of::<Option<pool::raw::Shared<'static, ()>>>() == mem::size_of::<usize>());
    assert!(
        mem::size_of::<Result<pool::raw::Shared<'static, ()>, crate::mem::rc::Error>>()
            == mem::size_of::<pool::raw::Shared<'static, ()>>()
    );
};

// SAFETY: this policy is installed only after the resident value is initialized.
unsafe impl<T> pool::raw::Policy<Resident<T>, ()> for Initialized {
    fn retire(mut entry: pool::raw::Terminal<'_, Resident<T>>) {
        // SAFETY: this policy is installed only after the resident value is initialized.
        unsafe { (*entry.get_mut().value.get()).assume_init_drop() };
        entry.recycle();
    }
}
