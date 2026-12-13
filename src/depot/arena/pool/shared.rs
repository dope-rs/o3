//! Fixed-capacity locally shared immutable-value pool.

use std::mem;

use crate::depot::arena::pool::{self, recycle};

#[derive(Debug)]
pub struct Resident<T> {
    pub(in crate::depot) references: crate::mem::raw::Count,
    pub(super) value: mem::MaybeUninit<T>,
}

#[derive(Debug)]
pub struct Initialized;

impl<T> Default for Resident<T> {
    fn default() -> Self {
        Self {
            references: crate::mem::raw::Count::empty(),
            value: mem::MaybeUninit::uninit(),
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
        mem::size_of::<pool::raw::Unique<'static, Resident<()>, Initialized>>()
            == mem::size_of::<usize>()
    );
    assert!(
        mem::size_of::<Option<pool::raw::Unique<'static, Resident<()>, Initialized>>>()
            == mem::size_of::<usize>()
    );
    assert!(mem::size_of::<pool::raw::Detached<()>>() == mem::size_of::<usize>());
    assert!(mem::size_of::<Option<pool::raw::Detached<()>>>() == mem::size_of::<usize>());
    assert!(mem::size_of::<pool::raw::Shared<'static, ()>>() == mem::size_of::<usize>());
    assert!(mem::size_of::<Option<pool::raw::Shared<'static, ()>>>() == mem::size_of::<usize>());
    assert!(
        mem::size_of::<Result<pool::raw::Shared<'static, ()>, crate::mem::rc::Error>>()
            == mem::size_of::<pool::raw::Shared<'static, ()>>()
    );
};
