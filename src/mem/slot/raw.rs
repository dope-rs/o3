use std::{
    marker::PhantomData,
    mem::{ManuallyDrop, MaybeUninit},
    ptr,
};

use crate::{
    base::{cell::region::Identity, marker::ThreadBound},
    mem::slot::{Halves, Join, Occupied, Vacant},
};

unsafe impl<T, B> crate::mem::raw::Convert<T> for Occupied<'_, T, B> {
    fn into(self) -> T {
        self.into_inner()
    }
}

pub(super) fn detach<'p, T, B>(owner: Occupied<'p, T, B>) -> &'p mut T {
    unsafe { ptr::read(&ManuallyDrop::new(owner).value) }
}

pub(super) fn clear<T, B>(owner: &mut Occupied<'_, T, B>) {
    unsafe { ptr::drop_in_place(owner.value) };
}

pub(super) fn release<'p, T, B>(owner: Occupied<'p, T, B>) -> Vacant<'p, T, B> {
    let bound = owner.bound;
    let value = ptr::from_mut(detach(owner)).cast::<MaybeUninit<T>>();
    Vacant {
        value: unsafe { &mut *value },
        bound,
        id: PhantomData,
    }
}

pub(super) fn take<'p, T, B>(owner: Occupied<'p, T, B>) -> (T, Vacant<'p, T, B>) {
    let vacant = release(owner);
    (unsafe { vacant.value.assume_init_read() }, vacant)
}

pub(super) fn split<'p, 'i, T, U, B>(
    pair: Vacant<'p, (T, U), B>,
) -> Halves<'p, 'i, T, U, B> {
    let bound = pair.bound;
    let whole = ptr::NonNull::from(pair.value);
    let base = whole.as_ptr().cast::<(T, U)>();
    let first = unsafe { &mut *(&raw mut (*base).0).cast::<MaybeUninit<T>>() };
    let second = unsafe { &mut *(&raw mut (*base).1).cast::<MaybeUninit<U>>() };
    (
        Vacant {
            value: first,
            bound,
            id: PhantomData,
        },
        Vacant {
            value: second,
            bound,
            id: PhantomData,
        },
        Join {
            pair: whole,
            bound,
            loan: PhantomData,
            seed: PhantomData,
            id: PhantomData,
        },
    )
}

pub(super) fn join<'p, 'i, T, U, B>(
    join: Join<'p, 'i, T, U, B>,
    first: Occupied<'p, T, Identity<'i>>,
    second: Occupied<'p, U, Identity<'i, 1>>,
) -> Occupied<'p, (T, U), B> {
    detach(first);
    detach(second);
    Occupied {
        value: unsafe { &mut *join.pair.as_ptr().cast::<(T, U)>() },
        bound: join.bound,
        id: PhantomData,
    }
}

pub trait Adopt<'p, T: 'p>: Into<*mut T> {
    /// # Safety
    /// Self is valid, aligned and exclusively owned for 'p, and holds no T that anything will drop.
    unsafe fn vacant(self) -> Vacant<'p, T> {
        Vacant::new(unsafe { &mut *self.into().cast::<MaybeUninit<T>>() })
    }

    /// # Safety
    /// Self is valid, aligned and exclusively owned for 'p, with one live unpinned T that nothing else drops.
    unsafe fn occupied(self) -> Occupied<'p, T> {
        Occupied {
            value: unsafe { &mut *self.into() },
            bound: ThreadBound::NEW,
            id: PhantomData,
        }
    }
}

impl<'p, T: 'p> Adopt<'p, T> for *mut T {}

pub trait Init<'p, T: 'p, B>: Into<Vacant<'p, T, B>> {
    /// # Safety
    /// This slot contains one valid, exclusively owned T with no prior pinning obligation.
    unsafe fn assume_init(self) -> Occupied<'p, T, B> {
        let vacant = self.into();
        Occupied {
            value: unsafe { vacant.value.assume_init_mut() },
            bound: vacant.bound,
            id: PhantomData,
        }
    }
}

impl<'p, T: 'p, B> Init<'p, T, B> for Vacant<'p, T, B> {}
