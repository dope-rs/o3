use std::{convert::Infallible, mem::ManuallyDrop};

use crate::{
    base::Either,
    mem::slot::{Fork, Leaf, Shape},
};

use crate::depot::queue::indexed::fifo::resident::sealed::{Domain, Place, SECOND};

#[repr(C)]
pub(super) struct Fields<I, O> {
    pub input: I,
    pub output: O,
}

#[repr(C)]
pub union Pair<I, O, N = ()> {
    first: ManuallyDrop<Fields<I, O>>,
    next: ManuallyDrop<N>,
}

#[repr(transparent)]
pub struct Return<J>(J);

pub struct End<S> {
    ptr: *mut S,
    pub(super) tag: u8,
}

impl<S> End<S> {
    pub(super) fn new<D: Domain>(place: &Place<D>) -> Self {
        Self {
            ptr: place.value.get().cast(),
            tag: place.kind.get(),
        }
    }

    fn project<T>(self) -> End<T> {
        End {
            ptr: self.ptr.cast(),
            tag: self.tag,
        }
    }
}

pub trait Routes: Shape {
    fn release(end: End<Self>, ordinal: usize, done: bool);
}

impl<L: Routes, R: Routes> Routes for Fork<L, R> {
    fn release(end: End<Self>, ordinal: usize, done: bool) {
        if ordinal <= L::WIDTH {
            L::release(end.project(), ordinal, done)
        } else {
            R::release(end.project(), ordinal - L::WIDTH, done)
        }
    }
}

impl<I, O, N> Routes for Leaf<Pair<I, O, N>>
where
    Pair<I, O, N>: Layout,
{
    fn release(end: End<Self>, _: usize, done: bool) {
        Pair::<I, O, N>::discard(end.project(), done)
    }
}

pub trait Closed {}

pub trait Layout: Closed + Sized {
    type Input;
    type Output;
    fn withdraw(end: End<Self>) -> Self::Output;
    fn discard(end: End<Self>, done: bool);
}

impl<I, O, N> Closed for Pair<I, O, N> {}
impl<J> Closed for Return<J> {}

pub trait Tail: Layout {}
impl<I, O> Tail for Pair<I, O> {}
impl<J> Tail for Return<J> {}

impl<I, O> Layout for Pair<I, O> {
    type Input = I;
    type Output = (I, O);

    fn withdraw(end: End<Self>) -> Self::Output {
        let Fields { input, output } = unsafe { end.ptr.cast::<Fields<I, O>>().read() };
        (input, output)
    }

    fn discard(end: End<Self>, done: bool) {
        let value = end.ptr.cast::<Fields<I, O>>();
        unsafe {
            if done {
                (&raw mut (*value).output).drop_in_place();
            }
            (&raw mut (*value).input).drop_in_place();
        }
    }
}

impl<J> Layout for Return<J> {
    type Input = Infallible;
    type Output = J;

    fn withdraw(end: End<Self>) -> J {
        unsafe { end.ptr.cast::<J>().read() }
    }

    fn discard(end: End<Self>, _: bool) {
        unsafe { end.ptr.cast::<J>().drop_in_place() }
    }
}

impl<I, O, N: Tail> Layout for Pair<I, O, N> {
    type Input = I;
    type Output = Either<(I, O), N::Output>;

    fn withdraw(end: End<Self>) -> Self::Output {
        if end.tag & SECOND == 0 {
            Either::Left(Pair::<I, O>::withdraw(end.project()))
        } else {
            Either::Right(N::withdraw(end.project()))
        }
    }

    fn discard(end: End<Self>, done: bool) {
        if end.tag & SECOND == 0 {
            Pair::<I, O>::discard(end.project(), done)
        } else {
            N::discard(end.project(), done)
        }
    }
}
