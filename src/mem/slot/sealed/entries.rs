use std::{
    borrow,
    marker::PhantomData,
    mem::{ManuallyDrop, MaybeUninit, offset_of},
    ops, ptr, slice,
};

use crate::{
    alloc::array,
    base::{
        Either,
        cell::region::{Identity, Sealed, Seed, Token},
        marker::ThreadBound,
    },
    mem::{
        self,
        slot::{self, Grant, Halves, Join, Product},
    },
};

#[derive(Debug)]
pub enum Bare {}

#[derive(Debug)]
pub enum Tagged {}

pub trait Carrier<T> {
    type Slot;
    type Guard<'p>
    where
        T: 'p;

    fn fill(place: &mut Self::Slot, value: T) -> Self::Guard<'_>;
}

impl<T> Carrier<T> for Bare {
    type Slot = MaybeUninit<T>;
    type Guard<'p>
        = slot::raw::Guard<'p, T>
    where
        T: 'p;

    fn fill(place: &mut Self::Slot, value: T) -> Self::Guard<'_> {
        slot::raw::Guard::new(place.write(value))
    }
}

impl<T> Carrier<T> for Tagged {
    type Slot = Option<T>;
    type Guard<'p>
        = mem::raw::Selected<&'p mut Option<T>, true>
    where
        T: 'p;

    fn fill(place: &mut Self::Slot, value: T) -> Self::Guard<'_> {
        mem::raw::Selected::fill(place, value)
    }
}

#[must_use = "fill the vacant slot or explicitly discard it"]
#[derive(Debug)]
#[repr(transparent)]
pub struct Vacant<'p, T: 'p, B = (), C: Carrier<T> = Bare> {
    pub(in crate::mem::slot) value: &'p mut C::Slot,
    pub(in crate::mem::slot) bound: ThreadBound,
    id: PhantomData<fn(B) -> B>,
}

#[derive(Debug)]
#[repr(transparent)]
pub struct Occupied<'p, T: 'p, B = (), C: Carrier<T> = Bare, G = <C as Carrier<T>>::Guard<'p>> {
    pub(in crate::mem::slot) value: G,
    pub(in crate::mem::slot) bound: ThreadBound,
    id: Grant<'p, T, C, B>,
}

#[repr(transparent)]
pub struct Child<'p, E, H, T> {
    root: ptr::NonNull<E>,
    loan: Grant<'p, T, Vacant<'p, E>, H>,
}

impl<'p, T> Vacant<'p, T> {
    pub fn new(value: &'p mut MaybeUninit<T>) -> Self {
        Self::place(value, ThreadBound::NEW)
    }

    pub fn get_mut(&mut self) -> &mut MaybeUninit<T> {
        self.value
    }

    fn body<H, U>(base: *mut T) -> *mut U {
        let offset = const {
            let offset = offset_of!(Product<H, (), (), U>, body);
            assert!(align_of::<U>() <= align_of::<T>());
            assert!(offset + size_of::<U>() <= size_of::<T>());
            offset
        };
        base.wrapping_byte_add(offset).cast()
    }

    pub fn after<H, U>(self) -> Vacant<'p, U> {
        unsafe { slot::raw::Guard::vacant(Self::body::<H, U>(self.value.as_mut_ptr())) }
    }

    pub fn insert_after<H, U>(self, value: U) -> Child<'p, T, H, U> {
        let child = Child::<T, H, U> {
            root: ptr::NonNull::from_mut(self.value).cast(),
            loan: PhantomData,
        };
        unsafe { child.body().write(value) };
        child
    }

    pub(crate) fn brand<B: Sealed>(self, _token: &Token<B>) -> Vacant<'p, T, B> {
        Vacant::place(self.value, self.bound)
    }
}

impl<'p, E, H, T> Child<'p, E, H, T> {
    fn body(&self) -> *mut T {
        Vacant::<E>::body::<H, T>(self.root.as_ptr())
    }

    pub fn get(&self) -> &T {
        unsafe { &*self.body() }
    }

    pub fn into_slot(self) -> Occupied<'p, T> {
        unsafe { slot::raw::Guard::occupied(ManuallyDrop::new(self).body()) }
    }

    pub fn take(self) -> (T, Vacant<'p, E>) {
        let child = ManuallyDrop::new(self);
        unsafe {
            (
                child.body().read(),
                slot::raw::Guard::vacant(child.root.as_ptr()),
            )
        }
    }
}

impl<E, H, T> Drop for Child<'_, E, H, T> {
    fn drop(&mut self) {
        unsafe { self.body().drop_in_place() };
    }
}

impl<'p, T, B, C: Carrier<T>> Vacant<'p, T, B, C> {
    pub(in crate::mem::slot) fn place(value: &'p mut C::Slot, bound: ThreadBound) -> Self {
        Self {
            value,
            bound,
            id: PhantomData,
        }
    }

    pub fn insert(self, value: T) -> Occupied<'p, T, B, C> {
        Occupied::live(C::fill(self.value, value), self.bound)
    }
}

impl<'p, T, U, B> Vacant<'p, (T, U), B> {
    pub fn split<'i, P, N>(self, _seed: Seed<'i, P, N>) -> Halves<'p, 'i, T, U, B, P> {
        let (whole, first, second) = slot::raw::project(self.value);
        unsafe { Join::fields(whole, first, second, self.bound) }
    }
}

impl<'p, T, B> Vacant<'p, T, B> {
    pub fn as_mut_ptr(&mut self) -> *mut T {
        self.value.as_mut_ptr()
    }
}

impl<'p, T, B, C: Carrier<T>> Occupied<'p, T, B, C> {
    pub(in crate::mem::slot) fn live(value: C::Guard<'p>, bound: ThreadBound) -> Self {
        Self {
            value,
            bound,
            id: PhantomData,
        }
    }
}

impl<'p, T, const ID: u8, P> From<Occupied<'p, T, Identity<'_, ID, P>>> for Occupied<'p, T> {
    fn from(value: Occupied<'p, T, Identity<'_, ID, P>>) -> Self {
        Self::live(value.value, value.bound)
    }
}

impl<'p, T, B> Occupied<'p, T, B> {
    pub fn get_mut(&mut self) -> &mut T {
        self.value.get_mut()
    }

    pub fn into_inner(self) -> T {
        self.take().0
    }

    pub fn take(self) -> (T, Vacant<'p, T, B>) {
        let place = self.value.uninit();
        (
            unsafe { place.assume_init_read() },
            Vacant::place(place, self.bound),
        )
    }
}

impl<'p, T> Occupied<'p, T> {
    pub fn detach(self) -> &'p mut T {
        self.value.detach()
    }

    pub fn into_uninit(self) -> Vacant<'p, T> {
        Vacant::place(self.value.uninit(), self.bound)
    }
}

impl<'p, T, E: Copy> Occupied<'p, Result<T, E>> {
    pub fn into_result(self) -> Result<Occupied<'p, T>, E> {
        let bound = self.bound;
        match self.detach() {
            Ok(value) => Ok(Occupied::live(slot::raw::Guard::new(value), bound)),
            Err(error) => Err(*error),
        }
    }
}

impl<'p, T> From<Occupied<'p, Option<T>>> for Option<Occupied<'p, T>> {
    fn from(source: Occupied<'p, Option<T>>) -> Self {
        let bound = source.bound;
        source
            .detach()
            .as_mut()
            .map(|value| Occupied::live(slot::raw::Guard::new(value), bound))
    }
}

impl<'p, L, R> Occupied<'p, Either<L, R>> {
    pub fn into_either(self) -> Either<Occupied<'p, L>, Occupied<'p, R>> {
        let bound = self.bound;
        match self.detach() {
            Either::Left(left) => Either::Left(Occupied::live(slot::raw::Guard::new(left), bound)),
            Either::Right(right) => {
                Either::Right(Occupied::live(slot::raw::Guard::new(right), bound))
            }
        }
    }
}

impl<'p, T, U, B> Occupied<'p, (T, U), B> {
    pub fn split(self) -> (Occupied<'p, T>, Occupied<'p, U>) {
        let bound = self.bound;
        let (first, second) = self.value.detach();
        (
            Occupied::live(slot::raw::Guard::new(first), bound),
            Occupied::live(slot::raw::Guard::new(second), bound),
        )
    }
}

impl<T, B> borrow::Borrow<T> for Occupied<'_, T, B> {
    fn borrow(&self) -> &T {
        self.value.get()
    }
}

impl<T, B> borrow::BorrowMut<T> for Occupied<'_, T, B> {
    fn borrow_mut(&mut self) -> &mut T {
        self.value.get_mut()
    }
}

impl<T, B> ops::Deref for Occupied<'_, T, B> {
    type Target = T;

    fn deref(&self) -> &T {
        self.value.get()
    }
}

impl<'p, T> From<mem::raw::Selected<&'p mut Option<T>, false>> for Vacant<'p, T, (), Tagged> {
    fn from(cell: mem::raw::Selected<&'p mut Option<T>, false>) -> Self {
        Self::place(cell.into_inner(), ThreadBound::NEW)
    }
}

impl<'p, T> From<mem::raw::Selected<&'p mut Option<T>, true>> for Occupied<'p, T, (), Tagged> {
    fn from(cell: mem::raw::Selected<&'p mut Option<T>, true>) -> Self {
        Self::live(cell, ThreadBound::NEW)
    }
}

impl<'p, T> Occupied<'p, T, (), Tagged> {
    pub fn clear(self) {
        drop(self.take().0);
    }

    pub fn get(&self) -> &T {
        self.value.get()
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.value.get_mut()
    }

    pub fn into_mut(self) -> &'p mut T {
        self.value.into_mut()
    }

    pub fn take(mut self) -> (T, Vacant<'p, T, (), Tagged>) {
        let value = unsafe { ptr::read(self.get_mut()) };
        let slot = self.value.into_inner();
        unsafe { ptr::write(slot, None) };
        (value, Vacant::place(slot, self.bound))
    }
}

impl<T> mem::Return for Occupied<'_, T, (), Tagged> {
    type Item = ();

    fn return_item(self, _: ()) {
        self.clear();
    }
}

impl<'p, T, const N: usize, B> array::raw::Site for Vacant<'p, [T; N], B> {
    type Item = T;
    type Place = ptr::NonNull<T>;
    type Full = Occupied<'p, [T; N], B>;

    fn extent(&self) -> usize {
        N
    }

    fn place(&mut self) -> Self::Place {
        ptr::NonNull::from_mut(self.value).cast()
    }

    fn settle(self, _: array::raw::Filled<Self>) -> Self::Full {
        unsafe { slot::raw::Guard::assume_init(self) }
    }
}

impl<T, const N: usize, B, P> array::raw::Fill<Vacant<'_, [T; N], B>, P> {
    pub fn as_slice(&self) -> &[T] {
        unsafe { slice::from_raw_parts(self.site().value.as_ptr().cast(), self.index()) }
    }
}

impl<T, const N: usize, B> array::raw::Fill<Vacant<'_, [T; N], B>, array::raw::Vacant> {
    pub fn get<'a, U>(&self, values: &'a [U; N]) -> &'a U {
        unsafe { values.get_unchecked(self.index()) }
    }
}

const _: () = {
    type Out<'a> = Vacant<'a, [u8; 1]>;
    assert!(size_of::<Child<'_, (), (), ()>>() == size_of::<usize>());
    assert!(size_of::<array::raw::Fill<Out<'_>>>() == 2 * size_of::<usize>());
    assert!(size_of::<array::raw::Fill<Out<'_>, array::raw::Vacant>>() == 2 * size_of::<usize>());
    assert!(size_of::<Occupied<'_, [u8; 1]>>() == size_of::<usize>());
};
