use std::{
    alloc::{Layout, LayoutError},
    cell::Cell,
    marker::PhantomData,
    mem::MaybeUninit,
    num::NonZero,
    ptr::NonNull,
};

use crate::{
    alloc,
    base::{marker::ThreadBound, num::bounded},
    depot::{Bounds, array},
    mem::slot,
};

mod cycle;
mod groups;
pub use cycle::Cycle;
pub use groups::Groups;

#[derive(Debug, Eq, PartialEq)]
pub enum GroupError {
    Occupied,
    Capacity { available: u32 },
}

#[derive(Clone, Copy)]
pub struct Row<T, K> {
    pub value: T,
    pub index: K,
    step: i8,
}

#[derive(Clone, Copy)]
pub struct Selected<'a, T, K> {
    row: NonNull<Row<T, K>>,
    cycle: PhantomData<&'a [Row<T, K>]>,
}

impl<'a, T: Copy, K: Copy> Selected<'a, T, K> {
    pub const fn row(self) -> &'a Row<T, K> {
        unsafe { self.row.as_ref() }
    }

    pub fn advance(self) -> Self {
        let step = isize::from(self.row().step);
        Self {
            row: unsafe { self.row.offset(step) },
            cycle: self.cycle,
        }
    }
}

/// Native positions in the fixed domain `0..N`.
/// # Safety
/// Values must identify positions below `N` bijectively; reconstruction is inverse.
pub unsafe trait BitIndex<const N: usize>: Copy {
    fn index(self) -> usize;
    fn from_index(slot: &array::Vacancy<N>) -> Self;
}

type Width = bounded::raw::NonZeroU32<1, 64>;
type Windows<'s, S, R> = (Slots<'s, S>, Slots<'s, R>);

#[derive(Debug)]
pub enum DuplexError {
    Entries {
        capacity: NonZero<usize>,
        width: usize,
    },
    Claims {
        claims: usize,
        error: LayoutError,
    },
    Send {
        entries: usize,
        error: LayoutError,
    },
    Receive {
        entries: usize,
        error: LayoutError,
    },
    JoinSend {
        claims: usize,
        entries: usize,
        error: LayoutError,
    },
    JoinReceive {
        claims: usize,
        entries: usize,
        error: LayoutError,
    },
    Allocation {
        size: usize,
        align: usize,
    },
}

pub struct Duplex<S, R> {
    claims: NonNull<Cell<u8>>,
    layout: Layout,
    send: NonNull<MaybeUninit<S>>,
    receive: NonNull<MaybeUninit<R>>,
    capacity: NonZero<usize>,
    width: Width,
    owner: PhantomData<(Cell<(S, R)>, ThreadBound)>,
}

pub struct Claim<'s>(&'s Cell<u8>);

impl<S, R> Duplex<S, R> {
    pub fn try_new(capacity: NonZero<usize>, width: Width) -> Result<Self, DuplexError> {
        let claims = capacity.get();
        let entries = claims
            .checked_mul(width.into_usize())
            .ok_or(DuplexError::Entries {
                capacity,
                width: width.into_usize(),
            })?;
        let sent = Layout::array::<MaybeUninit<S>>(entries)
            .map_err(|error| DuplexError::Send { entries, error })?;
        let recv = Layout::array::<MaybeUninit<R>>(entries)
            .map_err(|error| DuplexError::Receive { entries, error })?;
        let claim = Layout::array::<Cell<u8>>(claims)
            .map_err(|error| DuplexError::Claims { claims, error })?;
        let (layout, send) = claim.extend(sent).map_err(|error| DuplexError::JoinSend {
            claims,
            entries,
            error,
        })?;
        let (layout, receive) = layout
            .extend(recv)
            .map_err(|error| DuplexError::JoinReceive {
                claims,
                entries,
                error,
            })?;
        let layout = layout.pad_to_align();
        let base = alloc::raw::Layout::<u8>::try_allocate(layout).map_err(|alloc::Exhausted| {
            DuplexError::Allocation {
                size: layout.size(),
                align: layout.align(),
            }
        })?;
        unsafe {
            base.as_ptr().write_bytes(0, layout.size());
            Ok(Self {
                claims: base.cast(),
                layout,
                send: base.add(send).cast(),
                receive: base.add(receive).cast(),
                capacity,
                width,
                owner: PhantomData,
            })
        }
    }

    pub const fn capacity(&self) -> NonZero<usize> {
        self.capacity
    }

    pub const fn width(&self) -> Width {
        self.width
    }

    pub fn try_take(&self, index: usize) -> Result<Option<Windows<'_, S, R>>, Bounds> {
        if index >= self.capacity.get() {
            return Err(Bounds {
                index,
                capacity: self.capacity.get(),
            });
        }
        let claim = unsafe { self.claims.add(index).as_ref() };
        if claim.get() != 0 {
            return Ok(None);
        }
        claim.set(2);
        let offset = index * self.width.into_usize();
        unsafe {
            Ok(Some((
                Slots::new(self.send.add(offset), Claim(claim), self.width),
                Slots::new(self.receive.add(offset), Claim(claim), self.width),
            )))
        }
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

impl<S, R> Drop for Duplex<S, R> {
    fn drop(&mut self) {
        unsafe { alloc::raw::Layout::deallocate(self.layout, self.claims) };
    }
}

const _: () = {
    assert!(size_of::<Duplex<(), ()>>() <= 7 * size_of::<usize>());
    assert!(size_of::<DuplexError>() <= 3 * size_of::<usize>());
    assert!(size_of::<Claim<'_>>() == size_of::<usize>());
};

struct Region<'s, T> {
    entries: NonNull<MaybeUninit<T>>,
    width: Width,
    bits: u64,
    lifetime: PhantomData<&'s mut T>,
}

pub struct Slots<'s, T> {
    region: Region<'s, T>,
    claim: Claim<'s>,
}

pub struct Vacant<'a, 's, T> {
    region: &'a mut Region<'s, T>,
    index: usize,
}

pub struct Occupied<'a, 's, T>(Vacant<'a, 's, T>);

struct Positions(u64);

impl Iterator for Positions {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        if self.0 == 0 {
            return None;
        }
        let index = self.0.trailing_zeros() as usize;
        self.0 &= self.0 - 1;
        Some(index)
    }
}

impl<T> Region<'_, T> {
    fn index(&self, sequence: u64) -> usize {
        (sequence % u64::from(self.width.get())) as usize
    }

    fn at(&self, index: usize) -> *mut T {
        self.entries.as_ptr().wrapping_add(index).cast()
    }
}

impl<T> Drop for Region<'_, T> {
    fn drop(&mut self) {
        for index in Positions(self.bits) {
            unsafe { self.at(index).drop_in_place() };
        }
    }
}

impl<'s, T> Slots<'s, T> {
    unsafe fn new(entries: NonNull<MaybeUninit<T>>, claim: Claim<'s>, width: Width) -> Self {
        Self {
            region: Region {
                entries,
                width,
                bits: 0,
                lifetime: PhantomData,
            },
            claim,
        }
    }

    pub const fn len(&self) -> usize {
        self.region.width.into_usize()
    }

    pub const fn is_empty(&self) -> bool {
        self.region.bits == 0
    }

    pub fn into_claim(self) -> Claim<'s> {
        self.claim
    }

    pub fn get(&self, sequence: u64) -> Option<&T> {
        let index = self.region.index(sequence);
        if self.region.bits & (1 << index) == 0 {
            return None;
        }
        Some(unsafe { &*self.region.at(index) })
    }

    pub fn entry(&mut self, sequence: u64) -> Result<Occupied<'_, 's, T>, Vacant<'_, 's, T>> {
        let index = self.region.index(sequence);
        let place = Vacant {
            region: &mut self.region,
            index,
        };
        if place.region.bits & (1 << index) == 0 {
            Err(place)
        } else {
            Ok(Occupied(place))
        }
    }

    pub fn pop(&mut self) -> Option<T> {
        let mut active = Positions(self.region.bits);
        let index = active.next()?;
        self.region.bits = active.0;
        Some(unsafe { self.region.at(index).read() })
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        Positions(self.region.bits).map(|index| unsafe { &*self.region.at(index) })
    }
}

impl<'a, 's, T> Occupied<'a, 's, T> {
    pub fn into_ref(self) -> &'a T {
        unsafe { &*self.0.region.at(self.0.index) }
    }

    pub fn get_mut(&mut self) -> &mut T {
        unsafe { &mut *self.0.region.at(self.0.index) }
    }

    pub fn take(self) -> (Vacant<'a, 's, T>, T) {
        let place = self.0;
        place.region.bits &= !(1 << place.index);
        let occupied = unsafe { slot::raw::Guard::occupied(place.region.at(place.index)) };
        (place, occupied.into_inner())
    }
}

impl<T> Vacant<'_, '_, T> {
    pub fn insert(self, value: T) {
        unsafe { self.region.at(self.index).write(value) };
        self.region.bits |= 1 << self.index;
    }
}

const _: () = {
    assert!(size_of::<Slots<'static, ()>>() == 4 * size_of::<usize>());
    assert!(size_of::<Vacant<'static, 'static, ()>>() == 2 * size_of::<usize>());
    assert!(size_of::<Option<Vacant<'static, 'static, ()>>>() == 2 * size_of::<usize>());
};
