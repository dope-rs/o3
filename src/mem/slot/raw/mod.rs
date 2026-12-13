use std::{
    marker::PhantomData,
    mem::{ManuallyDrop, MaybeUninit},
    ptr,
};

use crate::{
    base::{Either, marker::ThreadBound},
    mem::slot::{Occupied, Vacant},
};

mod staged;
pub(super) use staged::Staged;

pub struct Prefix<S: Staged> {
    values: MaybeUninit<S>,
    leftover: usize,
    bound: ThreadBound,
}

pub enum Stage<'a, S: Staged> {
    Next(Place<'a, S>),
    Done(Full<'a, S>),
    Released,
}

pub struct Full<'a, S: Staged>(&'a mut Prefix<S>);

pub struct Node<'a, S, I = usize>(Vacant<'a, S>, I, usize);

/// # Safety
/// Each key selects a live aligned record in this array. Its first END bytes remain
/// exclusively writable as raw storage without drop obligations for the entire loan.
pub unsafe trait Records<const END: usize> {
    type Record;
    type Key;
    fn record(&mut self, key: Self::Key) -> (ptr::NonNull<Self::Record>, usize);
}

pub struct Field<'a, R, const START: usize, const END: usize>(
    ptr::NonNull<R>,
    PhantomData<&'a mut R>,
);

impl<'a, R, const END: usize> Field<'a, R, 0, END> {
    pub fn new<S: Records<END, Record = R>>(owner: &'a mut S, key: S::Key) -> Self {
        const { assert!(END > 0 && END <= size_of::<R>()) };
        let (base, index) = owner.record(key);
        Self(unsafe { base.add(index) }, PhantomData)
    }
}

impl<'a, R, const START: usize, const END: usize> Field<'a, R, START, END> {
    pub fn split<const MID: usize>(self) -> (Field<'a, R, START, MID>, Field<'a, R, MID, END>) {
        const { assert!(START < MID && MID < END) };
        (Field(self.0, PhantomData), Field(self.0, PhantomData))
    }

    pub fn write<T: Copy>(self, value: T) {
        const {
            assert!(size_of::<T>() == END - START);
            assert!(align_of::<R>() >= align_of::<T>() && START.is_multiple_of(align_of::<T>()));
        }
        unsafe { self.0.byte_add(START).cast::<T>().write(value) }
    }
}

type Place<'a, S> = Node<'a, S, &'a mut usize>;

impl<S: Staged> Default for Prefix<S> {
    fn default() -> Self {
        const { assert!(S::LEN < usize::MAX) };
        Self {
            values: MaybeUninit::uninit(),
            leftover: S::LEN,
            bound: ThreadBound::NEW,
        }
    }
}

impl<S: Staged> Prefix<S> {
    pub fn stage(&mut self) -> Stage<'_, S> {
        match self.leftover {
            0 => Stage::Done(Full(self)),
            usize::MAX => Stage::Released,
            _ => Stage::Next(Node(
                Vacant::place(&mut self.values, self.bound),
                &mut self.leftover,
                0,
            )),
        }
    }

    pub fn fields(&mut self) -> Node<'_, S> {
        Node(
            Vacant::place(&mut self.values, self.bound),
            self.leftover,
            0,
        )
    }

    pub const RELEASED: Self = Self {
        values: MaybeUninit::uninit(),
        leftover: usize::MAX,
        bound: ThreadBound::NEW,
    };
}

impl<S: Staged> Drop for Prefix<S> {
    fn drop(&mut self) {
        if self.leftover < S::LEN {
            unsafe { S::retire(self.values.as_mut_ptr(), self.leftover) };
        }
    }
}

impl<S: Staged> Full<'_, S> {
    pub fn take(self) -> S {
        self.0.leftover = usize::MAX;
        unsafe { self.0.values.assume_init_read() }
    }
}

impl<'a, L, R: Staged> Place<'a, (L, R)> {
    pub fn select(self) -> Either<Place<'a, L>, Place<'a, R>> {
        let Node(slot, leftover, after) = self;
        let (left, right) = fields(slot);
        let middle = after + R::LEN;
        if *leftover > middle {
            Either::Left(Node(left, leftover, middle))
        } else {
            Either::Right(Node(right, leftover, after))
        }
    }
}

impl<T> Place<'_, (T,)> {
    pub fn insert(self, value: T) {
        let Node(slot, leftover, after) = self;
        slot.value.write((value,));
        *leftover = after;
    }
}

impl<'a, L, R: Staged> Node<'a, (L, R)> {
    pub fn split(self) -> (Node<'a, L>, Node<'a, R>) {
        let Node(slot, leftover, after) = self;
        let (left, right) = fields(slot);
        (
            Node(left, leftover, after + R::LEN),
            Node(right, leftover, after),
        )
    }
}

impl<'a, T> Node<'a, (T,)> {
    pub fn get_mut(self) -> Option<&'a mut T> {
        let Node(slot, leftover, after) = self;
        if leftover <= after {
            Some(&mut unsafe { slot.value.assume_init_mut() }.0)
        } else {
            None
        }
    }
}

unsafe impl<T, B> crate::mem::raw::Convert<T> for Occupied<'_, T, B> {
    fn into(self) -> T {
        self.into_inner()
    }
}

#[derive(Debug)]
#[repr(transparent)]
pub struct Guard<'p, T>(ptr::NonNull<T>, PhantomData<&'p mut T>);

impl<'p, T> Guard<'p, T> {
    pub(super) fn new(value: &'p mut T) -> Self {
        Self(ptr::NonNull::from(value), PhantomData)
    }

    pub(super) fn get(&self) -> &T {
        unsafe { self.0.as_ref() }
    }

    pub(super) fn get_mut(&mut self) -> &mut T {
        unsafe { self.0.as_mut() }
    }

    pub(super) fn detach(self) -> &'p mut T {
        unsafe { ManuallyDrop::new(self).0.as_mut() }
    }

    pub(super) fn uninit(self) -> &'p mut MaybeUninit<T> {
        unsafe { &mut *ptr::from_mut(self.detach()).cast() }
    }
}

impl<T> Drop for Guard<'_, T> {
    fn drop(&mut self) {
        unsafe { self.0.drop_in_place() };
    }
}

type Fields<'p, T, U> = (
    ptr::NonNull<MaybeUninit<(T, U)>>,
    &'p mut MaybeUninit<T>,
    &'p mut MaybeUninit<U>,
);

pub(super) fn project<T, U>(pair: &mut MaybeUninit<(T, U)>) -> Fields<'_, T, U> {
    let whole = ptr::NonNull::from(pair);
    let base = whole.as_ptr().cast::<(T, U)>();
    let first = unsafe { &mut *(&raw mut (*base).0).cast::<MaybeUninit<T>>() };
    let second = unsafe { &mut *(&raw mut (*base).1).cast::<MaybeUninit<U>>() };
    (whole, first, second)
}

pub(crate) fn fields<'p, T, U>(pair: Vacant<'p, (T, U)>) -> (Vacant<'p, T>, Vacant<'p, U>) {
    let (_, first, second) = project(pair.value);
    (
        Vacant::place(first, pair.bound),
        Vacant::place(second, pair.bound),
    )
}

impl<'p, T> Guard<'p, T> {
    /// # Safety
    pub unsafe fn vacant(ptr: *mut T) -> Vacant<'p, T> {
        Vacant::new(unsafe { &mut *ptr.cast::<MaybeUninit<T>>() })
    }

    /// # Safety
    pub unsafe fn occupied(ptr: *mut T) -> Occupied<'p, T> {
        Occupied::live(Guard::new(unsafe { &mut *ptr }), ThreadBound::NEW)
    }

    /// # Safety
    /// This slot contains one valid, exclusively owned T with no prior pinning obligation.
    pub unsafe fn assume_init<B>(vacant: Vacant<'p, T, B>) -> Occupied<'p, T, B> {
        Occupied::live(
            Guard::new(unsafe { vacant.value.assume_init_mut() }),
            vacant.bound,
        )
    }
}
