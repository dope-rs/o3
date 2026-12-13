use std::{
    mem::{MaybeUninit, forget},
    pin::Pin,
};

use crate::{
    base::{cell::region::Identity, marker::ThreadBound},
    mem::slot::{self, Bare, Occupied, Vacant},
};

pub struct Boxed<M, A, B, C, D, E>(M, A, B, C, D, E, ThreadBound);

type Brand<'p, 'env, const I: u8> = Identity<'p, I, &'p &'env ()>;
type Field<'p, 'env, T, const I: u8> = Vacant<'p, T, Brand<'p, 'env, I>>;
type Live<'p, 'env, T, const I: u8> =
    Occupied<'p, T, Brand<'p, 'env, I>, Bare, slot::raw::Guard<'p, T>>;

type Filled<'p, 'env, M, A, B, C, D, E> = (
    M,
    Live<'p, 'env, A, 0>,
    Live<'p, 'env, B, 1>,
    Live<'p, 'env, C, 2>,
    Live<'p, 'env, D, 3>,
    Live<'p, 'env, E, 4>,
);

type Pins<'p, M, A, B, C, D, E> = (
    &'p mut M,
    Pin<&'p mut A>,
    Pin<&'p mut B>,
    Pin<&'p mut C>,
    Pin<&'p mut D>,
    Pin<&'p mut E>,
);

unsafe fn field<'p, 'env, T, const I: u8>(ptr: *mut T) -> Field<'p, 'env, T, I> {
    Vacant::place(
        unsafe { &mut *ptr.cast::<MaybeUninit<T>>() },
        ThreadBound::NEW,
    )
}

impl<M, A, B, C, D, E> Boxed<M, A, B, C, D, E> {
    pub fn try_new<'env, X>(
        fill: impl for<'p> FnOnce(
            Field<'p, 'env, A, 0>,
            Field<'p, 'env, B, 1>,
            Field<'p, 'env, C, 2>,
            Field<'p, 'env, D, 3>,
            Field<'p, 'env, E, 4>,
        ) -> Result<Filled<'p, 'env, M, A, B, C, D, E>, X>
        + 'env,
    ) -> Result<Pin<Box<Self>>, X>
    where
        Self: 'env,
    {
        let mut storage = Box::<Self>::new_uninit();
        let base = storage.as_mut_ptr();
        let (meta, a, b, c, d, e) = unsafe {
            fill(
                field(&raw mut (*base).1),
                field(&raw mut (*base).2),
                field(&raw mut (*base).3),
                field(&raw mut (*base).4),
                field(&raw mut (*base).5),
            )?
        };
        forget((a, b, c, d, e));
        unsafe {
            (&raw mut (*base).0).write(meta);
            (&raw mut (*base).6).write(ThreadBound::NEW);
            Ok(Box::into_pin(storage.assume_init()))
        }
    }

    pub fn project(self: Pin<&mut Self>) -> Pins<'_, M, A, B, C, D, E> {
        unsafe {
            let product = self.get_unchecked_mut();
            (
                &mut product.0,
                Pin::new_unchecked(&mut product.1),
                Pin::new_unchecked(&mut product.2),
                Pin::new_unchecked(&mut product.3),
                Pin::new_unchecked(&mut product.4),
                Pin::new_unchecked(&mut product.5),
            )
        }
    }
}
