use std::{
    marker::PhantomData,
    mem::{MaybeUninit, forget},
    ptr,
};

use crate::{
    base::{
        cell::region::{Identity, Seed},
        marker::ThreadBound,
    },
    mem::slot::{self, Grant, Halves, Occupied, Vacant},
};

pub(in crate::mem::slot) mod sum;

#[repr(C)]
pub struct Product<T, M, H, B> {
    pub tag: T,
    pub prefix: M,
    pub head: H,
    pub body: B,
}

#[derive(Debug)]
#[repr(transparent)]
pub struct Join<'p, 'i, H: 'p, B: 'p, G = (), P = (), R: 'p = (H, B)> {
    pair: ptr::NonNull<MaybeUninit<R>>,
    bound: ThreadBound,
    loan: Grant<'p, R, (&'p mut H, &'p mut B, Identity<'i, 0, P>), G>,
}

impl<'p, 'i, H, B, G, P, R> Join<'p, 'i, H, B, G, P, R> {
    pub(super) unsafe fn fields(
        pair: ptr::NonNull<MaybeUninit<R>>,
        head: &'p mut MaybeUninit<H>,
        body: &'p mut MaybeUninit<B>,
        bound: ThreadBound,
    ) -> Halves<'p, 'i, H, B, G, P, R> {
        (
            Vacant::place(head, bound),
            Vacant::place(body, bound),
            Self {
                pair,
                bound,
                loan: PhantomData,
            },
        )
    }

    unsafe fn finish(mut self) -> Occupied<'p, R, G> {
        unsafe { slot::raw::Guard::assume_init(Vacant::place(self.pair.as_mut(), self.bound)) }
    }
}

impl<'p, 'i, H, B, G, P> Join<'p, 'i, H, B, G, P> {
    pub fn insert(
        self,
        first: Occupied<'p, H, Identity<'i, 0, P>>,
        second: Occupied<'p, B, Identity<'i, 1, P>>,
    ) -> Occupied<'p, (H, B), G> {
        forget((first, second));
        unsafe { self.finish() }
    }
}

impl<'p, 'i, T: Copy, M, H, B, G, P> Join<'p, 'i, H, B, G, P, Product<T, M, H, B>> {
    pub fn insert(
        self,
        tag: T,
        prefix: M,
        head: Occupied<'p, H, Identity<'i, 0, P>>,
        body: Occupied<'p, B, Identity<'i, 1, P>>,
    ) -> Occupied<'p, Product<T, M, H, B>, G> {
        forget((head, body));
        let base = self.pair.as_ptr().cast::<Product<T, M, H, B>>();
        unsafe {
            (&raw mut (*base).prefix).write(prefix);
            (&raw mut (*base).tag).write(tag);
            self.finish()
        }
    }
}

impl<'p, T: Copy, M, H, B, G> Vacant<'p, Product<T, M, H, B>, G> {
    pub fn fields<'i, P, N>(
        self,
        _seed: Seed<'i, P, N>,
    ) -> Halves<'p, 'i, H, B, G, P, Product<T, M, H, B>> {
        let whole = ptr::NonNull::from_mut(self.value);
        let base = whole.as_ptr().cast::<Product<T, M, H, B>>();
        unsafe {
            let head = (&raw mut (*base).head).cast::<MaybeUninit<H>>();
            let body = (&raw mut (*base).body).cast::<MaybeUninit<B>>();
            Join::fields(whole, &mut *head, &mut *body, self.bound)
        }
    }
}

impl<'p, T: Copy, M, H, B> Occupied<'p, Product<T, M, H, B>> {
    pub fn parts(self) -> (T, M, H, Occupied<'p, B>) {
        let base = self.value.uninit().as_mut_ptr();
        unsafe {
            (
                (&raw const (*base).tag).read(),
                (&raw const (*base).prefix).read(),
                (&raw const (*base).head).read(),
                Occupied::live(slot::raw::Guard::new(&mut (*base).body), self.bound),
            )
        }
    }

    pub fn split(self) -> (Occupied<'p, T>, Occupied<'p, H>, Occupied<'p, B>)
    where
        M: Copy,
    {
        let Product {
            tag, head, body, ..
        } = self.value.detach();
        (
            Occupied::live(slot::raw::Guard::new(tag), self.bound),
            Occupied::live(slot::raw::Guard::new(head), self.bound),
            Occupied::live(slot::raw::Guard::new(body), self.bound),
        )
    }
}
