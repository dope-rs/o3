//! Single-value ownership in exclusively borrowed, uninitialized storage.

use std::{borrow, marker::PhantomData, mem::MaybeUninit, ops, ptr};

use crate::base::{
    cell::region::{Brand, Identity, Seed, Token},
    marker::ThreadBound,
};

pub mod raw;

#[derive(Debug)]
#[repr(transparent)]
pub struct Vacant<'p, T, B = ()> {
    value: &'p mut MaybeUninit<T>,
    bound: ThreadBound,
    id: PhantomData<fn(B) -> B>,
}

#[derive(Debug)]
#[repr(transparent)]
pub struct Occupied<'p, T, B = ()> {
    value: &'p mut T,
    bound: ThreadBound,
    id: PhantomData<fn(B) -> B>,
}

impl<'p, T> Vacant<'p, T> {
    pub fn new(value: &'p mut MaybeUninit<T>) -> Self {
        Self {
            value,
            bound: ThreadBound::NEW,
            id: PhantomData,
        }
    }

    pub fn brand<B: Brand>(self, _token: &Token<B>) -> Vacant<'p, T, B> {
        Vacant {
            value: self.value,
            bound: self.bound,
            id: PhantomData,
        }
    }
}

#[derive(Debug)]
#[repr(transparent)]
pub struct Join<'p, 'i, T, U, B = ()> {
    pair: ptr::NonNull<MaybeUninit<(T, U)>>,
    bound: ThreadBound,
    loan: PhantomData<&'p mut (T, U)>,
    seed: PhantomData<Identity<'i>>,
    id: PhantomData<fn(B) -> B>,
}

type Halves<'p, 'i, T, U, B> = (
    Vacant<'p, T, Identity<'i>>,
    Vacant<'p, U, Identity<'i, 1>>,
    Join<'p, 'i, T, U, B>,
);

impl<'p, T, U, B> Vacant<'p, (T, U), B> {
    pub fn split<'i>(self, _seed: Seed<'i>) -> Halves<'p, 'i, T, U, B> {
        raw::split(self)
    }
}

impl<'p, 'i, T, U, B> Join<'p, 'i, T, U, B> {
    pub fn insert(
        self,
        first: Occupied<'p, T, Identity<'i>>,
        second: Occupied<'p, U, Identity<'i, 1>>,
    ) -> Occupied<'p, (T, U), B> {
        raw::join(self, first, second)
    }
}

impl<'p, T, B> Vacant<'p, T, B> {
    pub fn get_mut(&mut self) -> &mut MaybeUninit<T> {
        self.value
    }

    pub fn insert(self, value: T) -> Occupied<'p, T, B> {
        Occupied {
            value: self.value.write(value),
            bound: self.bound,
            id: PhantomData,
        }
    }
}

impl<'p, T, B> Occupied<'p, T, B> {
    pub fn get_mut(&mut self) -> &mut T {
        self.value
    }

    pub fn detach(self) -> &'p mut T {
        raw::detach(self)
    }

    pub fn into_inner(self) -> T {
        self.take().0
    }

    pub fn take(self) -> (T, Vacant<'p, T, B>) {
        raw::take(self)
    }

    pub fn into_uninit(self) -> Vacant<'p, T, B> {
        raw::release(self)
    }
}

impl<'p, T, U, B> Occupied<'p, (T, U), B> {
    pub fn split(self) -> (Occupied<'p, T>, Occupied<'p, U>) {
        let bound = self.bound;
        let (first, second) = self.detach();
        (
            Occupied {
                value: first,
                bound,
                id: PhantomData,
            },
            Occupied {
                value: second,
                bound,
                id: PhantomData,
            },
        )
    }
}

impl<T, B> borrow::Borrow<T> for Occupied<'_, T, B> {
    fn borrow(&self) -> &T {
        self.value
    }
}

impl<T, B> borrow::BorrowMut<T> for Occupied<'_, T, B> {
    fn borrow_mut(&mut self) -> &mut T {
        self.value
    }
}

impl<T, B> ops::Deref for Occupied<'_, T, B> {
    type Target = T;

    fn deref(&self) -> &T {
        self.value
    }
}

impl<T, B> Drop for Occupied<'_, T, B> {
    fn drop(&mut self) {
        raw::clear(self);
    }
}

const _: () = {
    assert!(size_of::<Occupied<'_, ()>>() == size_of::<usize>());
    assert!(size_of::<Option<Occupied<'_, ()>>>() == size_of::<usize>());
    assert!(size_of::<Vacant<'_, ()>>() == size_of::<usize>());
    assert!(size_of::<Option<Vacant<'_, ()>>>() == size_of::<usize>());
    assert!(size_of::<Vacant<'_, (), Identity<'_>>>() == size_of::<usize>());
    assert!(size_of::<Occupied<'_, (), Identity<'_, 1>>>() == size_of::<usize>());
    assert!(size_of::<Join<'_, '_, (), ()>>() == size_of::<usize>());
};
