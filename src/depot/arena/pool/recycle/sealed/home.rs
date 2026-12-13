use std::{
    cell::UnsafeCell,
    marker::PhantomData,
    mem::{ManuallyDrop, MaybeUninit},
    pin::Pin,
    ptr::NonNull,
};

use crate::{
    alloc::{self, array},
    base::{Either, cell::region::Seed},
    depot::{
        arena::pool::{self, recycle},
        capacity::Count,
    },
    mem::slot,
};

struct Slot<H, B> {
    metadata: H,
    value: MaybeUninit<B>,
}

impl<H: Default, B> Default for Slot<H, B> {
    fn default() -> Self {
        Self {
            metadata: H::default(),
            value: MaybeUninit::uninit(),
        }
    }
}

type Place<H, B> = UnsafeCell<Slot<H, B>>;
type Brand<'d, P, H, B> = PhantomData<*mut (&'d (), P, H, B)>;

pub struct Absent<'d, P>(PhantomData<*mut (&'d (), P)>);

pub struct Fixed<'d, P, H, B> {
    _cells: array::raw::Block<Place<H, B>, Count>,
    _brand: Brand<'d, P, H, B>,
}

pub struct Stock<'d, P, H, B, const FULL: bool> {
    store: recycle::Store<Place<H, B>>,
    brand: Brand<'d, P, H, B>,
}

pub struct Slots<H, B = ()>(recycle::Store<Place<H, B>>);

impl<H, B> Slots<H, B> {
    pub fn try_new(count: Count) -> Result<Self, alloc::Error>
    where
        H: Default,
    {
        Ok(Self(recycle::Store::try_new(count)?))
    }

    pub fn bind<'d, P, N>(self, _: Seed<'d, P, N>) -> Stock<'d, P, H, B, false> {
        Stock {
            store: self.0,
            brand: PhantomData,
        }
    }
}

pub enum Storage<'d, P, H, B> {
    Absent(Absent<'d, P>),
    Fixed(Fixed<'d, P, H, B>),
    Full(Stock<'d, P, H, B, true>),
    Pooled(Stock<'d, P, H, B, false>),
}

pub enum Staged {}
pub enum Live {}

#[must_use]
#[repr(transparent)]
pub struct Home<'d, P, H, B, S = ()> {
    cell: NonNull<Place<H, B>>,
    brand: Brand<'d, P, H, B>,
    phase: PhantomData<S>,
}

#[must_use]
#[repr(transparent)]
pub struct Ticket<'d, P, H, B> {
    pool: NonNull<recycle::Header<Place<H, B>>>,
    brand: Brand<'d, P, H, B>,
}

impl<'d, P, H, B> Storage<'d, P, H, B> {
    pub fn absent<N>(_: Seed<'d, P, N>) -> Self {
        Self::Absent(Absent(PhantomData))
    }

    pub fn try_fixed<N>(
        count: Count,
        _: Seed<'d, P, N>,
    ) -> Result<(Self, impl ExactSizeIterator<Item = Home<'d, P, H, B>>), alloc::Error>
    where
        H: Default,
    {
        let mut cells = array::raw::Block::try_new(count, ())?.defaults();
        let start: *mut Place<H, B> = cells.as_mut_ptr();
        let homes = (0..count.get()).map(move |index| Home {
            cell: unsafe { NonNull::new_unchecked(start.wrapping_add(index)) },
            brand: PhantomData,
            phase: PhantomData,
        });
        let fixed = Fixed {
            _cells: cells,
            _brand: PhantomData,
        };
        Ok((Self::Fixed(fixed), homes))
    }

    pub fn try_full<N>(
        count: Count,
        _: Seed<'d, P, N>,
    ) -> Result<(Self, impl ExactSizeIterator<Item = Ticket<'d, P, H, B>>), alloc::Error>
    where
        H: Default,
    {
        let store = recycle::Store::try_new(count)?;
        let pool = NonNull::from(store.vacancies());
        let tickets = (0..count.get()).map(move |_index| Ticket {
            pool,
            brand: PhantomData,
        });
        let stock = Stock {
            store,
            brand: PhantomData,
        };
        Ok((Self::Full(stock), tickets))
    }

    pub fn try_new<N>(count: Count, seed: Seed<'d, P, N>) -> Result<Self, alloc::Error>
    where
        H: Default,
    {
        Ok(Self::Pooled(Slots::try_new(count)?.bind(seed)))
    }
}

impl<'d, P, H, B, const FULL: bool> Stock<'d, P, H, B, FULL> {
    fn restore(&self, home: Home<'d, P, H, B>) -> pool::raw::Detached<Place<H, B>> {
        unsafe { pool::raw::Detached::from_ptr(home.cell) }
    }
}

impl<'d, P, H, B> Stock<'d, P, H, B, false> {
    pub fn take(&self) -> Option<Home<'d, P, H, B>> {
        self.store.take().map(Home::pooled)
    }

    pub fn recycle(&self, home: Home<'d, P, H, B>) {
        drop(self.restore(home));
    }
}

impl<'d, P, H> Stock<'d, P, H, (), false> {
    pub fn pin<'a>(&'a self, home: &'a mut Home<'d, P, H, ()>) -> Pin<&'a mut H> {
        unsafe { metadata(home.cell) }
    }

    pub fn view<'a>(&'a self, home: &'a Home<'d, P, H, ()>) -> Pin<&'a H> {
        unsafe { home.shared() }
    }
}

impl<'d, P, H, B> Stock<'d, P, H, B, true> {
    pub fn recycle(&self, home: Home<'d, P, H, B>) -> Ticket<'d, P, H, B> {
        drop(self.restore(home));
        Ticket {
            pool: NonNull::from(self.store.vacancies()),
            brand: self.brand,
        }
    }
}

impl<'d, P, H, B> Ticket<'d, P, H, B> {
    fn reserve<'a>(&self, _: &'a Storage<'d, P, H, B>) -> pool::raw::Unique<'a, Place<H, B>> {
        unsafe { pool::raw::Unique::take(self.pool.as_ref()) }
    }

    pub fn bind(self, arena: &Storage<'d, P, H, B>) -> Home<'d, P, H, B> {
        Home::pooled(self.reserve(arena))
    }

    pub fn bind_mut<'a>(
        slot: &'a mut Either<Self, Home<'d, P, H, B>>,
        arena: &'a mut Storage<'d, P, H, B>,
    ) -> (Pin<&'a mut H>, bool) {
        let (cell, fresh) = match slot {
            Either::Left(ticket) => {
                let home = Home::pooled(ticket.reserve(arena));
                let cell = home.cell;
                *slot = Either::Right(home);
                (cell, true)
            }
            Either::Right(home) => (home.cell, false),
        };
        (unsafe { metadata(cell) }, fresh)
    }
}

unsafe fn metadata<'a, H, B>(cell: NonNull<Place<H, B>>) -> Pin<&'a mut H> {
    unsafe { Pin::new_unchecked(&mut (*UnsafeCell::raw_get(cell.as_ptr())).metadata) }
}

impl<'d, P, H, B, S> Home<'d, P, H, B, S> {
    fn phase<N>(self) -> Home<'d, P, H, B, N> {
        Home {
            cell: self.cell,
            brand: self.brand,
            phase: PhantomData,
        }
    }

    fn value(&self) -> *mut B {
        let slot = UnsafeCell::raw_get(self.cell.as_ptr());
        unsafe { (&raw mut (*slot).value).cast() }
    }

    pub fn pin<'a>(&'a mut self, _: &'a mut Storage<'d, P, H, B>) -> Pin<&'a mut H> {
        unsafe { metadata(self.cell) }
    }

    pub fn view<'a>(&'a self, _: &'a Storage<'d, P, H, B>) -> Pin<&'a H> {
        unsafe { self.shared() }
    }

    unsafe fn shared(&self) -> Pin<&H> {
        unsafe { Pin::new_unchecked(&(*UnsafeCell::raw_get(self.cell.as_ptr())).metadata) }
    }
}

impl<'d, P, H, B> Home<'d, P, H, B> {
    fn pooled(entry: pool::raw::Unique<'_, Place<H, B>>) -> Self {
        let detached = ManuallyDrop::new(unsafe { entry.detach() });
        Self {
            cell: detached.as_ptr(),
            brand: PhantomData,
            phase: PhantomData,
        }
    }

    pub fn insert(self, _: &mut Storage<'d, P, H, B>, value: B) -> Home<'d, P, H, B, Live> {
        unsafe { self.value().write(value) };
        self.phase()
    }
}

impl<'d, P, H, T, K> Home<'d, P, H, (T, K)> {
    pub fn stage(
        self,
        _: &mut Storage<'d, P, H, (T, K)>,
        first: T,
    ) -> Home<'d, P, H, (T, K), Staged> {
        unsafe { (&raw mut (*self.value()).0).write(first) };
        self.phase()
    }
}

impl<'d, P, H, T, K> Home<'d, P, H, (T, K), Staged> {
    pub fn get<'a>(&'a self, _: &'a Storage<'d, P, H, (T, K)>) -> &'a T {
        unsafe { &(*self.value()).0 }
    }

    pub fn publish(self, _: &Storage<'d, P, H, (T, K)>, second: K) -> Home<'d, P, H, (T, K), Live> {
        unsafe { (&raw mut (*self.value()).1).write(second) };
        self.phase()
    }

    pub fn clear(self, arena: &Storage<'d, P, H, (T, K)>) -> Home<'d, P, H, (T, K)> {
        self.reject(arena).0
    }

    pub fn reject<'a>(
        self,
        _: &'a Storage<'d, P, H, (T, K)>,
    ) -> (Home<'d, P, H, (T, K)>, slot::Occupied<'a, T>) {
        let first = unsafe { slot::raw::Guard::occupied(&raw mut (*self.value()).0) };
        (self.phase(), first)
    }
}

impl<'d, P, H, B> Home<'d, P, H, B, Live> {
    pub fn parts<'a>(&'a mut self, _: &'a Storage<'d, P, H, B>) -> (Pin<&'a mut H>, &'a B) {
        unsafe { (metadata(self.cell), &*self.value()) }
    }

    pub fn retire<'a>(
        self,
        _: &'a Storage<'d, P, H, B>,
    ) -> (Home<'d, P, H, B>, slot::Occupied<'a, B>) {
        let value = unsafe { slot::raw::Guard::occupied(self.value()) };
        (self.phase(), value)
    }
}
