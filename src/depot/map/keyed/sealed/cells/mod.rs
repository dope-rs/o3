use std::{convert::Infallible, marker::PhantomData, mem, num::NonZero, ptr};

pub(in crate::depot::map::keyed) mod journal;
pub(in crate::depot::map::keyed) mod planes;

use crate::{
    alloc,
    depot::map::{
        Entry, Plan,
        keyed::{
            Cell, Fixed, HasSlot, Key, Probe, Rows, Store, Uneven,
            inline::{Gap, Occupied, Vacant},
        },
    },
    mem::sealed,
};

#[repr(transparent)]
pub struct Cells<S> {
    pub(in crate::depot::map::keyed) rows: S,
}

pub(in crate::depot::map::keyed) struct Thin<'a, C> {
    base: ptr::NonNull<Option<C>>,
    mask: usize,
    life: PhantomData<&'a [Option<C>]>,
}

pub(in crate::depot::map::keyed) struct Wide<'a, C> {
    rows: &'a mut [Option<C>],
}

#[derive(Clone, Copy)]
pub(in crate::depot::map::keyed) struct At(pub(in crate::depot::map::keyed) usize);

pub(in crate::depot::map::keyed) struct Seen<'a, C> {
    lane: Thin<'a, C>,
    pub(in crate::depot::map::keyed) at: At,
    pub(in crate::depot::map::keyed) cell: &'a C,
}

pub(in crate::depot::map::keyed) struct Spot<'a, C, T> {
    lane: Wide<'a, C>,
    at: At,
    phase: PhantomData<T>,
}

pub(in crate::depot::map::keyed) struct Met;

pub(in crate::depot::map::keyed) struct Never {
    pub(in crate::depot::map::keyed) home: u64,
}

struct ByKey<Q> {
    key: Q,
}

pub(in crate::depot::map::keyed) trait Lane<C>: Sized {
    type Held: AsRef<C>;
    type Free;
    fn open(self, at: usize) -> Entry<Self::Held, Self::Free>;
    fn next(held: Self::Held) -> (Self, usize);
}

pub(in crate::depot::map::keyed) trait Test<C> {
    type Hit;
    fn home(&self) -> u64;
    fn test(&self, cell: &C) -> Option<Self::Hit>;
}

pub(in crate::depot::map::keyed) fn walk<C, L: Lane<C>, T: Test<C>>(
    lane: L,
    test: &T,
) -> Entry<(L::Held, T::Hit), L::Free> {
    probe(lane, test, test.home() as usize)
}

fn probe<C, L: Lane<C>, T: Test<C>>(
    mut lane: L,
    test: &T,
    mut at: usize,
) -> Entry<(L::Held, T::Hit), L::Free> {
    loop {
        match lane.open(at) {
            Entry::Vacant(free) => return Entry::Vacant(free),
            Entry::Occupied(held) => match test.test(held.as_ref()) {
                Some(hit) => return Entry::Occupied((held, hit)),
                None => (lane, at) = L::next(held),
            },
        }
    }
}

impl<C> Cells<Box<[Option<C>]>> {
    pub fn try_new(plan: Plan) -> Result<Self, alloc::Error> {
        Ok(Self {
            rows: alloc::Global.try_blank(plan.cells())?,
        })
    }
}

impl<C, const N: usize> Cells<[Option<C>; N]> {
    pub const fn new() -> Self {
        const { assert!(N.is_power_of_two()) };
        Self {
            rows: [const { None }; N],
        }
    }
}

impl<C, const N: usize> Cells<Fixed<Option<C>, N>> {
    pub fn try_fixed() -> Result<Self, alloc::Error> {
        Ok(Self {
            rows: Fixed::try_new()?,
        })
    }
}

impl<C, const N: usize> Default for Cells<[Option<C>; N]> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S> Cells<S> {
    pub fn over<C>(rows: S) -> Result<Self, Uneven>
    where
        S: Store<Option<C>>,
    {
        let cells = rows.as_ref();
        if !cells.len().is_power_of_two() || cells.iter().any(Option::is_some) {
            return Err(Uneven);
        }
        Ok(Self { rows })
    }

    pub fn count<C>(&self) -> usize
    where
        S: Rows<Option<C>>,
    {
        self.rows.count()
    }

    pub(in crate::depot::map::keyed) fn values<'a, C: 'a>(&'a self) -> impl Iterator<Item = &'a C>
    where
        S: Rows<Option<C>>,
    {
        self.rows.as_ref().iter().flatten()
    }

    pub fn clear<C>(&mut self)
    where
        S: Store<Option<C>>,
    {
        self.rows.as_mut().fill_with(Default::default);
    }

    pub fn get<C, Q: Probe<C>>(&self, key: Q) -> Option<&C>
    where
        S: Rows<Option<C>>,
    {
        match walk(self.thin(), &ByKey { key }) {
            Entry::Occupied((seen, Met)) => Some(seen.cell),
            Entry::Vacant(_) => None,
        }
    }

    pub fn occupied<C, Q: Probe<C>>(&mut self, key: Q) -> Option<Occupied<'_, C, ()>>
    where
        S: Store<Option<C>>,
    {
        match walk(self.wide(), &ByKey { key }) {
            Entry::Occupied((held, Met)) => Some(Occupied { len: (), held }),
            Entry::Vacant(_) => None,
        }
    }

    pub fn entry<C, Q: Key<C>>(
        &mut self,
        key: Q,
    ) -> Entry<Occupied<'_, C, ()>, Vacant<'_, C, Q, ()>>
    where
        S: Store<Option<C>>,
    {
        self.wide().entry(key)
    }

    pub fn bind<C: Cell>(&mut self, cell: C) -> Occupied<'_, C, ()>
    where
        S: Store<Option<C>>,
    {
        Occupied {
            len: (),
            held: self.wide().bind(cell),
        }
    }

    pub fn remove<C: Cell, Q: Probe<C>>(&mut self, key: Q) -> Option<C>
    where
        S: Store<Option<C>>,
    {
        Some(self.occupied(key)?.into_inner())
    }

    pub(in crate::depot::map::keyed) fn thin<C>(&self) -> Thin<'_, C>
    where
        S: Rows<Option<C>>,
    {
        Thin {
            mask: self.rows.count().wrapping_sub(1),
            base: ptr::NonNull::from(self.rows.as_ref()).cast(),
            life: PhantomData,
        }
    }

    pub(in crate::depot::map::keyed) fn wide<C>(&mut self) -> Wide<'_, C>
    where
        S: Store<Option<C>>,
    {
        Wide {
            rows: self.rows.as_mut(),
        }
    }
}

impl<'a, C> Lane<C> for Thin<'a, C> {
    type Held = Seen<'a, C>;
    type Free = At;

    fn open(self, at: usize) -> Entry<Seen<'a, C>, At> {
        let at = At(at & self.mask);
        match unsafe { self.base.add(at.0).as_ref() } {
            Some(cell) => Entry::Occupied(Seen {
                lane: self,
                at,
                cell,
            }),
            None => Entry::Vacant(at),
        }
    }

    fn next(held: Seen<'a, C>) -> (Self, usize) {
        (held.lane, held.at.0.wrapping_add(1))
    }
}

impl<C> AsRef<C> for Seen<'_, C> {
    fn as_ref(&self) -> &C {
        self.cell
    }
}

impl<'a, C> Wide<'a, C> {
    pub(in crate::depot::map::keyed) fn by_slot(self, slot: NonZero<u32>) -> Option<Spot<'a, C, C>>
    where
        C: HasSlot,
    {
        let at = self
            .rows
            .iter()
            .position(|item| item.as_ref().is_some_and(|cell| cell.slot() == slot))?;
        Some(self.spot(At(at)))
    }

    fn spot<T>(self, at: At) -> Spot<'a, C, T> {
        Spot {
            lane: self,
            at,
            phase: PhantomData,
        }
    }

    pub(in crate::depot::map::keyed) fn lend(&mut self) -> Wide<'_, C> {
        Wide { rows: self.rows }
    }

    pub(in crate::depot::map::keyed) fn cell(self, at: At) -> &'a mut Option<C> {
        unsafe { self.rows.get_unchecked_mut(at.0) }
    }

    pub(in crate::depot::map::keyed) fn locate<T: Test<C>>(mut self, test: &T) -> Spot<'a, C, C> {
        let mut at = test.home() as usize;
        loop {
            (self, at) = match probe(self, test, at) {
                Entry::Occupied((held, _)) => return held,
                Entry::Vacant(free) => (free.lane, free.at.0.wrapping_add(1)),
            };
        }
    }
}

impl<'a, C> Lane<C> for Wide<'a, C> {
    type Held = Spot<'a, C, C>;
    type Free = Spot<'a, C, Option<C>>;

    fn open(self, at: usize) -> Entry<Spot<'a, C, C>, Spot<'a, C, Option<C>>> {
        let at = At(at & self.rows.len().wrapping_sub(1));
        if unsafe { self.rows.get_unchecked(at.0) }.is_some() {
            Entry::Occupied(self.spot(at))
        } else {
            Entry::Vacant(self.spot(at))
        }
    }

    fn next(held: Spot<'a, C, C>) -> (Self, usize) {
        (held.lane, held.at.0.wrapping_add(1))
    }
}

impl<'a, C> Spot<'a, C, Option<C>> {
    pub(in crate::depot::map::keyed) fn into_cell(self) -> &'a mut Option<C> {
        self.lane.cell(self.at)
    }

    pub(in crate::depot::map::keyed) fn fill(self, cell: C) -> Spot<'a, C, C> {
        unsafe { ptr::write(self.lane.rows.get_unchecked_mut(self.at.0), Some(cell)) };
        self.lane.spot(self.at)
    }
}

impl<C> AsRef<C> for Spot<'_, C, C> {
    fn as_ref(&self) -> &C {
        unsafe { sealed::initialized(self.lane.rows.get_unchecked(self.at.0)) }
    }
}

impl<'a, C> Spot<'a, C, C> {
    pub(in crate::depot::map::keyed) fn get_mut(&mut self) -> &mut C {
        unsafe { sealed::initialized_mut(self.lane.rows.get_unchecked_mut(self.at.0)) }
    }

    pub(in crate::depot::map::keyed) fn detach(self) -> &'a mut C {
        unsafe { sealed::initialized_mut(self.lane.cell(self.at)) }
    }

    pub(in crate::depot::map::keyed) fn take(self) -> (C, Wide<'a, C>, At) {
        let cell = unsafe { self.lane.rows.get_unchecked_mut(self.at.0) };
        let taken = unsafe { ptr::read(sealed::initialized_mut(cell)) };
        unsafe { ptr::write(cell, None) };
        (taken, self.lane, self.at)
    }

    pub(in crate::depot::map::keyed) fn wipe(self) -> (Wide<'a, C>, At) {
        let (taken, lane, at) = self.take();
        drop(taken);
        (lane, at)
    }
}

impl<'a, C: Cell> Spot<'a, C, C> {
    pub(in crate::depot::map::keyed) fn close(self) -> (C, Wide<'a, C>) {
        let (taken, lane, hole) = self.take();
        (taken, lane.mend(hole))
    }
}

pub(in crate::depot::map::keyed) trait Origin<C> {
    fn home(&self, cell: &C) -> u64;
}

impl<C: Cell> Origin<C> for () {
    fn home(&self, cell: &C) -> u64 {
        cell.home()
    }
}

impl<'a, C> Wide<'a, C> {
    pub(in crate::depot::map::keyed) fn mend(self, hole: At) -> Self
    where
        C: Cell,
    {
        self.mend_by(hole, &())
    }

    pub(in crate::depot::map::keyed) fn mend_by(
        mut self,
        mut hole: At,
        owner: &impl Origin<C>,
    ) -> Self {
        let mask = self.rows.len().wrapping_sub(1);
        let mut next = hole;
        loop {
            next = At(next.0.wrapping_add(1) & mask);
            let source = self.lend().cell(next);
            let Some(cell) = source else {
                return self;
            };
            let home = owner.home(cell) as usize;
            if next.0.wrapping_sub(home) & mask > hole.0.wrapping_sub(home) & mask {
                let moved = source.take();
                mem::forget(mem::replace(self.lend().cell(hole), moved));
                hole = next;
            }
        }
    }
}

impl<C, Q: Probe<C>> Test<C> for ByKey<Q> {
    type Hit = Met;

    fn home(&self) -> u64 {
        self.key.hash()
    }

    fn test(&self, cell: &C) -> Option<Met> {
        self.key.same(cell).and(Some(Met))
    }
}

impl<C> Test<C> for Never {
    type Hit = Infallible;

    fn home(&self) -> u64 {
        self.home
    }

    fn test(&self, _: &C) -> Option<Infallible> {
        None
    }
}

impl<'s, C> Cells<&'s mut [Option<C>]> {
    pub fn into_entry<Q: Key<C>>(self, key: Q) -> Entry<Occupied<'s, C, ()>, Gap<'s, C, Q>> {
        Wide { rows: self.rows }.entry(key)
    }
}

impl<'a, C> Wide<'a, C> {
    fn entry<Q: Key<C>, F: From<Vacant<'a, C, Q, ()>>>(
        self,
        key: Q,
    ) -> Entry<Occupied<'a, C, ()>, F> {
        match walk(self, &ByKey { key }) {
            Entry::Occupied((held, Met)) => Entry::Occupied(Occupied { len: (), held }),
            Entry::Vacant(free) => Entry::Vacant(F::from(Vacant { len: (), free, key })),
        }
    }

    pub(in crate::depot::map::keyed) fn bind(self, cell: C) -> Spot<'a, C, C>
    where
        C: Cell,
    {
        match walk(self, &Never { home: cell.home() }) {
            Entry::Occupied((_, never)) => match never {},
            Entry::Vacant(free) => free.fill(cell),
        }
    }
}

impl<C, T> Spot<'_, C, T> {
    pub(in crate::depot::map::keyed) fn at(&self) -> At {
        self.at
    }
}

const _: () = {
    assert!(size_of::<Thin<u64>>() == size_of::<&[u64]>());
    assert!(size_of::<Cells<[Option<u64>; 4]>>() == size_of::<[Option<u64>; 4]>());
    assert!(size_of::<Wide<u64>>() == size_of::<&[u64]>());
    assert!(size_of::<Spot<u64, u64>>() == size_of::<&[u64]>() + size_of::<usize>());
    assert!(size_of::<Spot<u64, Option<u64>>>() == size_of::<Spot<u64, u64>>());
    assert!(size_of::<At>() == size_of::<usize>());
    assert!(size_of::<Met>() == 0);
    assert!(size_of::<Option<Met>>() == size_of::<bool>());
};
