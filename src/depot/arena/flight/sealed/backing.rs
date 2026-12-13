use std::{marker::PhantomData, mem, ptr::NonNull};

use crate::{
    base::{cell::region, num::bounded},
    depot::arena::{
        flight::sealed::{
            ATTACHED, BOUND, Brand, Entry, Live, Slots, Wire,
            entry::Vacant,
            handles::{Complete, Issuer, Reserved, Stopped, Ticket},
            store::{Cell, Group},
        },
        slab,
    },
    mem::slot,
};

pub struct Backing<'d, P, T: Copy, const I: u32, const G: u32, B: 'd> {
    slots: Slots<'d, P, T, I, G, B>,
}

pub struct Place<'s, 'd, P, T: Copy, const I: u32, const G: u32, B: 'd, J> {
    vacant: Vacant<'s, 'd, P, T, I, G, B>,
    owner: PhantomData<*mut J>,
}

#[must_use]
pub struct Staged<'s, 'q, 'd, P, T: Copy, const I: u32, const G: u32, B: 'd, J> {
    filled: slot::Occupied<'s, B, J>,
    reserved: Reserved<'q, 'd, P, T, I, G>,
}

#[repr(transparent)]
pub struct Key<'d, P, T: Copy, const I: u32, const G: u32> {
    wire: Wire<T, I, G>,
    owner: Brand<'d, P, T>,
}

impl<P, T: Copy, const I: u32, const G: u32> Key<'_, P, T, I, G> {
    pub fn wire(&self) -> Wire<T, I, G> {
        self.wire
    }
}

type Grant<'s, 'd, P, T, const I: u32, const G: u32, B, J> =
    (Place<'s, 'd, P, T, I, G, B, J>, slot::Vacant<'s, B, J>);

impl<'d, P, T: Copy, const I: u32, const G: u32, B: 'd> Backing<'d, P, T, I, G, B> {
    pub(super) fn new(slots: Slots<'d, P, T, I, G, B>) -> Self {
        Self { slots }
    }

    pub(super) unsafe fn pointer(entry: NonNull<Entry<T, I, G>>) -> *mut B {
        let cell = entry.cast::<Cell<T, B, I, G>>().as_ptr();
        unsafe { (*cell).backing.get().cast() }
    }

    pub fn place<'s, 'j, Q, N>(
        &'s mut self,
        seed: region::Seed<'j, Q, N>,
    ) -> Result<Grant<'s, 'd, P, T, I, G, B, region::Identity<'j, 0, Q>>, slab::Vacancy> {
        let (place, slot) = Place::new(self.slots.try_vacancy()?);
        Ok((place, slot.brand(&seed.token())))
    }

    unsafe fn transfer<'s, const MASK: usize>(live: Live<'d, P, T, I, G>) -> slot::Occupied<'s, B> {
        let backing = unsafe { Self::pointer(live.entry) };
        live.release::<MASK>();
        unsafe { slot::raw::Guard::occupied(backing) }
    }

    pub fn take(
        &mut self,
        done: Complete<'d, P, T, I, G, true>,
    ) -> Result<Option<slot::Occupied<'_, B>>, Complete<'d, P, T, I, G, true>> {
        match done.live().attachment(self.slots.group) {
            Some(true) => Ok(Some(unsafe {
                Self::transfer::<{ ATTACHED | BOUND }>(done.into_live())
            })),
            Some(false) => Ok(None),
            None => Err(done),
        }
    }

    fn cursor(&mut self) -> Retire<'_, 'd, P, T, I, G, B> {
        let (next, left) = unsafe { Group::cells(self.slots.group) };
        Retire {
            next,
            left,
            owner: PhantomData,
        }
    }

    pub fn retire<'s>(
        &'s mut self,
        _: &'s Stopped<'_, 'd, P, T, I, G>,
    ) -> Retire<'s, 'd, P, T, I, G, B> {
        self.cursor()
    }
}

pub struct Retire<'s, 'd, P, T: Copy, const I: u32, const G: u32, B: 'd> {
    next: NonNull<Cell<T, B, I, G>>,
    left: usize,
    owner: PhantomData<&'s mut Backing<'d, P, T, I, G, B>>,
}

impl<'d, P, T: Copy, const I: u32, const G: u32, B: 'd> Retire<'_, 'd, P, T, I, G, B> {
    fn attached<const STOPPED: bool>(&mut self) -> Option<Live<'d, P, T, I, G>> {
        while self.left != 0 {
            let entry = self.next.cast::<Entry<T, I, G>>();
            self.next = unsafe { self.next.add(1) };
            self.left -= 1;
            if unsafe { entry.as_ref() }.is_attached::<STOPPED>() {
                return Some(Live {
                    entry,
                    owner: PhantomData,
                });
            }
        }
        None
    }
}

impl<'s, 'd, P, T: Copy, const I: u32, const G: u32, B: 'd> Iterator
    for Retire<'s, 'd, P, T, I, G, B>
{
    type Item = (T, slot::Occupied<'s, B>);

    fn next(&mut self) -> Option<Self::Item> {
        let live = self.attached::<true>()?;
        Some((live.value(), unsafe { Backing::transfer::<ATTACHED>(live) }))
    }
}

impl<'d, P, T: Copy, const I: u32, const G: u32, B: 'd> Drop for Backing<'d, P, T, I, G, B> {
    fn drop(&mut self) {
        let mut cursor = self.cursor();
        while let Some(live) = cursor.attached::<false>() {
            drop(unsafe { Self::transfer::<ATTACHED>(live) });
        }
    }
}

impl<'s, 'd, P, T: Copy, const I: u32, const G: u32, B: 'd, J> Place<'s, 'd, P, T, I, G, B, J> {
    pub(super) fn new(vacant: Vacant<'s, 'd, P, T, I, G, B>) -> (Self, slot::Vacant<'s, B>) {
        let slot =
            unsafe { slot::raw::Guard::vacant(Backing::<P, T, I, G, B>::pointer(vacant.entry())) };
        let place = Self {
            vacant,
            owner: PhantomData,
        };
        (place, slot)
    }

    pub fn index<const MAX: u32>(&self) -> bounded::raw::U32<0, MAX> {
        const { assert!(I > 0 && I <= u32::BITS && MAX == Wire::<T, I, G>::MASK) };
        bounded::raw::U32::mask(self.vacant.low())
    }

    pub fn stage<'q>(
        self,
        value: T,
        filled: slot::Occupied<'s, B, J>,
        issuer: &Issuer<'q, 'd, P, T, I, G>,
    ) -> Staged<'s, 'q, 'd, P, T, I, G, B, J> {
        Staged {
            filled,
            reserved: Reserved::new(self.vacant.occupy(value), issuer),
        }
    }
}

impl<'d, P, T: Copy, const I: u32, const G: u32, B: 'd, J> Staged<'_, '_, 'd, P, T, I, G, B, J> {
    pub fn wire(&self) -> Wire<T, I, G> {
        self.reserved.wire()
    }

    pub fn key(&self) -> Key<'d, P, T, I, G> {
        Key {
            wire: self.wire(),
            owner: PhantomData,
        }
    }

    pub fn backing(&mut self) -> &mut B {
        self.filled.get_mut()
    }

    pub fn commit(self) {
        mem::forget(self.filled);
        mem::forget(self.reserved);
    }
}

impl<'d, P, T: Copy, const I: u32, const G: u32, B: Copy + 'd>
    Staged<'_, '_, 'd, P, T, I, G, B, ()>
{
    pub fn ticket(self) -> Ticket<'d, P, T, I, G, B> {
        let Self { reserved, filled } = self;
        reserved.commit().attach(filled)
    }
}
