use std::{
    alloc::Layout,
    mem::{ManuallyDrop, MaybeUninit, offset_of},
    ops::ControlFlow,
    ptr, slice,
};

use crate::{
    base::cell::region::Identity,
    mem::slot::{self, Join, Occupied, Product, Vacant},
};

type Slots<T, U, const N: usize> = slot::Fork<[MaybeUninit<T>; N], [MaybeUninit<U>; N]>;

#[repr(C)]
pub struct Packed<T, U, const N: usize> {
    slots: Slots<T, U, N>,
    split: usize,
}

pub struct Pack<'a, T: 'a, U: 'a, const N: usize, B, const LEAD: bool> {
    output: Vacant<'a, Packed<T, U, N>, B>,
    split: usize,
    next: usize,
}

pub struct Place<'a, T: 'a, U: 'a, const N: usize, B, const LEAD: bool>(Pack<'a, T, U, N, B, LEAD>);

impl<T, U, const N: usize> Packed<T, U, N> {
    const fn admit() {
        assert!(N < usize::MAX);
        assert!(size_of::<T>() <= size_of::<U>());
        assert!(align_of::<T>() <= align_of::<U>());
        assert!(offset_of!(Slots<T, U, N>, left) == 0);
        assert!(offset_of!(Slots<T, U, N>, right) == 0);
        assert!(offset_of!(Self, slots) == 0);
        let array = Layout::new::<[U; N]>();
        assert!(size_of::<Slots<T, U, N>>() == array.size());
        assert!(align_of::<Slots<T, U, N>>() == array.align());
        assert!(matches!(
            array.extend(Layout::new::<usize>()),
            Ok((layout, offset)) if offset_of!(Self, split) == offset
                && size_of::<Self>() == layout.pad_to_align().size()
                && align_of::<Self>() == layout.align()
        ));
    }

    pub fn parts(&self) -> Option<(&[T], &[U])> {
        let split = self.split;
        if split == usize::MAX {
            return None;
        }
        let base = ptr::from_ref(&self.slots);
        unsafe {
            Some((
                slice::from_raw_parts(base.cast::<T>(), split),
                slice::from_raw_parts(base.cast::<U>().add(split), N - split),
            ))
        }
    }

    unsafe fn clear(base: *mut Self, split: usize, len: usize) {
        unsafe {
            ptr::drop_in_place(ptr::slice_from_raw_parts_mut(base.cast::<T>(), split));
            ptr::drop_in_place(ptr::slice_from_raw_parts_mut(
                base.cast::<U>().add(split),
                len - split,
            ));
        }
    }
}

impl<T, U, const N: usize> Drop for Packed<T, U, N> {
    fn drop(&mut self) {
        if self.split != usize::MAX {
            unsafe { Self::clear(self, self.split, N) };
        }
    }
}

impl<'a, T, U, const N: usize, B> Vacant<'a, Packed<T, U, N>, B> {
    pub fn pack(self) -> Pack<'a, T, U, N, B, true> {
        const { Packed::<T, U, N>::admit() };
        Pack {
            output: self,
            split: 0,
            next: 0,
        }
    }

    pub fn unobserved(self) -> Occupied<'a, Packed<T, U, N>, B> {
        const { Packed::<T, U, N>::admit() };
        unsafe { self.publish(usize::MAX) }
    }

    unsafe fn publish(mut self, split: usize) -> Occupied<'a, Packed<T, U, N>, B> {
        unsafe {
            (&raw mut (*self.as_mut_ptr()).split).write(split);
            slot::raw::Guard::assume_init(self)
        }
    }
}

type Step<'a, T, U, const N: usize, B, const LEAD: bool> =
    ControlFlow<Occupied<'a, Packed<T, U, N>, B>, Place<'a, T, U, N, B, LEAD>>;

impl<'a, T, U, const N: usize, B, const LEAD: bool> Pack<'a, T, U, N, B, LEAD> {
    fn prefix(&self) -> usize {
        if LEAD { self.next } else { self.split }
    }

    fn into_output(self) -> Vacant<'a, Packed<T, U, N>, B> {
        let pack = ManuallyDrop::new(self);
        unsafe { ptr::read(&pack.output) }
    }

    pub fn next(self) -> Step<'a, T, U, N, B, LEAD> {
        if self.next != N {
            return ControlFlow::Continue(Place(self));
        }
        let split = self.prefix();
        ControlFlow::Break(unsafe { self.into_output().publish(split) })
    }
}

impl<T, U, const N: usize, B, const LEAD: bool> Drop for Pack<'_, T, U, N, B, LEAD> {
    fn drop(&mut self) {
        let split = self.prefix();
        unsafe { Packed::clear(self.output.as_mut_ptr(), split, self.next) };
    }
}

impl<'a, T, U, const N: usize, B, const LEAD: bool> Place<'a, T, U, N, B, LEAD> {
    unsafe fn append<V>(self, value: V) -> Pack<'a, T, U, N, B, LEAD> {
        let mut pack = self.0;
        let base = pack.output.as_mut_ptr().cast::<V>();
        unsafe { base.add(pack.next).write(value) };
        pack.next += 1;
        pack
    }

    pub fn insert(self, value: U) -> Pack<'a, T, U, N, B, false> {
        let split = self.0.prefix();
        let pack = unsafe { self.append(value) };
        Pack {
            split,
            next: pack.next,
            output: pack.into_output(),
        }
    }
}

impl<'a, T, U, const N: usize, B> Place<'a, T, U, N, B, true> {
    pub fn row(self, value: T) -> Pack<'a, T, U, N, B, true> {
        unsafe { self.append(value) }
    }
}

type Head<'a, 'i, T, U, const N: usize, P> = Occupied<'a, Packed<T, U, N>, Identity<'i, 0, P>>;

type Transfer<'a, 'i, T, U, const N: usize, P, J> =
    Result<Occupied<'a, [T; N]>, (J, Head<'a, 'i, T, U, N, P>)>;

impl<'a, 'i, T, U, const N: usize, M, P>
    Join<'a, 'i, Packed<T, U, N>, M, (), P, Product<(), (), Packed<T, U, N>, M>>
{
    pub fn try_array(self, head: Head<'a, 'i, T, U, N, P>) -> Transfer<'a, 'i, T, U, N, P, Self> {
        if head.split != N {
            return Err((self, head));
        }
        let rows = head.value.uninit();
        let array = unsafe { &mut *rows.as_mut_ptr().cast::<[T; N]>() };
        Ok(Occupied::live(slot::raw::Guard::new(array), head.bound))
    }
}
