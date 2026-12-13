use std::{marker::PhantomData, mem::MaybeUninit, ptr::NonNull};

use o3::{depot::queue::ring, mem::slot};

#[repr(transparent)]
pub struct Tagged<T>(pub u64, pub PhantomData<fn(T) -> T>);

pub struct Owner<'a>(PhantomData<&'a mut [u64; 4]>);
pub struct Permit<Op>(PhantomData<fn(Op) -> Op>);

impl ring::raw::Access for Owner<'_> {
    type Entry = u64;
    type Permit<Op> = Permit<Op>;
}

impl<'a> Owner<'a> {
    pub fn bind(values: &'a mut [u64; 4], position: u32) -> ring::raw::Plane<Self> {
        unsafe {
            ring::raw::Plane::new(NonNull::from(values).cast(), 3, position, Self(PhantomData))
        }
    }

    pub fn edit(plane: &mut ring::raw::Plane<Self>) -> ring::raw::Reservation<'_, Self, u64, 1> {
        plane.reserve(Permit(PhantomData))
    }

    pub fn push<const N: usize>(plane: &mut ring::raw::Plane<Self>, values: &[Tagged<()>; N]) {
        const { assert!(N <= 4) };
        plane.reserve(Permit(PhantomData)).push(values);
    }

    pub fn front(plane: &mut ring::raw::Plane<Self>) -> ring::raw::Peek<'_, Self, Tagged<u8>> {
        plane.front(Permit(PhantomData))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Record(pub u64, pub u32, pub u16, pub u16);

pub struct Records(pub [MaybeUninit<Record>; 2]);

unsafe impl slot::raw::Records<14> for Records {
    type Record = Record;
    type Key = bool;

    fn record(&mut self, key: bool) -> (NonNull<Record>, usize) {
        (NonNull::from(&mut self.0).cast(), usize::from(key))
    }
}

pub trait Fill<T> {
    fn fill(&mut self, items: impl IntoIterator<Item = T>);
}

impl<T> Fill<T> for ring::Fifo<T> {
    fn fill(&mut self, items: impl IntoIterator<Item = T>) {
        for value in items {
            assert!(self.vacant().map(|slot| slot.push_back(value)).is_some());
        }
    }
}
