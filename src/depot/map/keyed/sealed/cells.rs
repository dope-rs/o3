use std::{convert::Infallible, marker::PhantomData, mem, ptr};

use crate::{
    alloc::{self, BoxSliceExt},
    depot::map::{
        Entry, Plan,
        keyed::{
            Cell, Fixed, Key, Probe, Rows, Store, Uneven,
            inline::{Occupied, Vacant},
        },
    },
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
    base: ptr::NonNull<Option<C>>,
    mask: usize,
    life: PhantomData<&'a mut [Option<C>]>,
}

#[derive(Clone, Copy)]
pub(in crate::depot::map::keyed) struct At(usize);

pub(in crate::depot::map::keyed) struct Seen<'a, C> {
    lane: Thin<'a, C>,
    at: At,
    pub(in crate::depot::map::keyed) cell: &'a C,
}

pub(in crate::depot::map::keyed) struct Spot<'a, C, T> {
    lane: Wide<'a, C>,
    at: At,
    cell: &'a mut T,
}

pub(in crate::depot::map::keyed) struct Met;

pub(in crate::depot::map::keyed) struct Never {
    pub(in crate::depot::map::keyed) home: u64,
}

struct ByKey<Q> {
    key: Q,
}

pub(in crate::depot::map::keyed) trait Lane<C>: Sized {
    type Held;
    type Free;
    fn open(self, at: usize) -> Entry<Self::Held, Self::Free>;
    fn peek(held: &Self::Held) -> &C;
    fn next(held: Self::Held) -> (Self, usize);
}

pub(in crate::depot::map::keyed) trait Test<C> {
    type Hit;
    fn home(&self) -> u64;
    fn test(&self, cell: &C) -> Option<Self::Hit>;
}

pub(in crate::depot::map::keyed) fn walk<C, L: Lane<C>, T: Test<C>>(
    mut lane: L,
    test: &T,
) -> Entry<(L::Held, T::Hit), L::Free> {
    let mut at = test.home() as usize;
    loop {
        match lane.open(at) {
            Entry::Vacant(free) => return Entry::Vacant(free),
            Entry::Occupied(held) => match test.test(L::peek(&held)) {
                Some(hit) => return Entry::Occupied((held, hit)),
                None => (lane, at) = L::next(held),
            },
        }
    }
}

impl<C> Cells<Box<[Option<C>]>> {
    pub fn try_new(plan: Plan) -> Result<Self, alloc::Error> {
        Ok(Self {
            rows: Box::try_blank(plan.buckets().max(1))?,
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
        const { assert!(N.is_power_of_two()) };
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
        let cells = rows.rows();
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
        self.rows.rows().iter().flatten()
    }

    pub fn clear<C>(&mut self)
    where
        S: Store<Option<C>>,
    {
        self.rows.rows_mut().fill_with(Default::default);
    }

    pub fn get<C, Q: Probe<C>>(&self, key: Q) -> Option<&C>
    where
        S: Rows<Option<C>>,
    {
        match walk(self.thin(), &ByKey { key }) {
            Entry::Occupied((seen, Met)) => Some(seen.cell),
            Entry::Vacant(()) => None,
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

    pub(in crate::depot::map::keyed) fn locate<C, Q: Probe<C>>(
        &mut self,
        key: Q,
    ) -> Occupied<'_, C, ()>
    where
        S: Store<Option<C>>,
    {
        Occupied {
            len: (),
            held: self.wide().locate(&ByKey { key }),
        }
    }

    pub(in crate::depot::map::keyed) fn thin<C>(&self) -> Thin<'_, C>
    where
        S: Rows<Option<C>>,
    {
        Thin {
            mask: self.rows.count().wrapping_sub(1),
            base: ptr::NonNull::from(self.rows.rows()).cast(),
            life: PhantomData,
        }
    }

    pub(in crate::depot::map::keyed) fn wide<C>(&mut self) -> Wide<'_, C>
    where
        S: Store<Option<C>>,
    {
        Wide {
            mask: self.rows.count().wrapping_sub(1),
            base: ptr::NonNull::from(self.rows.rows_mut()).cast(),
            life: PhantomData,
        }
    }
}

impl<'a, C> Thin<'a, C> {
    fn at(&self, raw: usize) -> At {
        At(raw & self.mask)
    }

    fn cell(&self, at: At) -> &'a Option<C> {
        unsafe { self.base.add(at.0).as_ref() }
    }
}

impl<'a, C> Lane<C> for Thin<'a, C> {
    type Held = Seen<'a, C>;
    type Free = ();

    fn open(self, at: usize) -> Entry<Seen<'a, C>, ()> {
        let at = self.at(at);
        match self.cell(at) {
            Some(cell) => Entry::Occupied(Seen {
                lane: self,
                at,
                cell,
            }),
            None => Entry::Vacant(()),
        }
    }

    fn peek<'h>(held: &'h Seen<'a, C>) -> &'h C {
        held.cell
    }

    fn next(held: Seen<'a, C>) -> (Self, usize) {
        (held.lane, held.at.0.wrapping_add(1))
    }
}

impl<'a, C> Wide<'a, C> {
    fn thin(&self) -> Thin<'_, C> {
        Thin {
            base: self.base,
            mask: self.mask,
            life: PhantomData,
        }
    }

    pub(in crate::depot::map::keyed) fn lend(&mut self) -> Wide<'_, C> {
        Wide {
            base: self.base,
            mask: self.mask,
            life: PhantomData,
        }
    }

    pub(in crate::depot::map::keyed) fn cell(self, at: At) -> &'a mut Option<C> {
        unsafe { self.base.add(at.0).as_mut() }
    }

    pub(in crate::depot::map::keyed) fn locate<T: Test<C>>(mut self, test: &T) -> Spot<'a, C, C> {
        let mut at = test.home() as usize;
        loop {
            (self, at) = match self.open(at) {
                Entry::Occupied(held) if test.test(held.cell).is_some() => return held,
                Entry::Occupied(held) => Self::next(held),
                Entry::Vacant(free) => (free.lane, free.at.0.wrapping_add(1)),
            };
        }
    }
}

impl<'a, C> Lane<C> for Wide<'a, C> {
    type Held = Spot<'a, C, C>;
    type Free = Spot<'a, C, Option<C>>;

    fn open(self, at: usize) -> Entry<Spot<'a, C, C>, Spot<'a, C, Option<C>>> {
        let at = self.thin().at(at);
        match unsafe { self.base.add(at.0).as_mut() } {
            Some(cell) => Entry::Occupied(Spot {
                lane: self,
                at,
                cell,
            }),
            cell @ None => Entry::Vacant(Spot {
                lane: self,
                at,
                cell,
            }),
        }
    }

    fn peek<'h>(held: &'h Spot<'a, C, C>) -> &'h C {
        held.cell
    }

    fn next(held: Spot<'a, C, C>) -> (Self, usize) {
        (held.lane, held.at.0.wrapping_add(1))
    }
}

impl<'a, C, T> Spot<'a, C, T> {
    pub(in crate::depot::map::keyed) fn get(&self) -> &T {
        self.cell
    }

    pub(in crate::depot::map::keyed) fn get_mut(&mut self) -> &mut T {
        self.cell
    }

    pub(in crate::depot::map::keyed) fn detach(self) -> &'a mut T {
        self.cell
    }
}

impl<'a, C> Spot<'a, C, Option<C>> {
    pub(in crate::depot::map::keyed) fn fill(self, cell: C) -> Spot<'a, C, C> {
        mem::forget(self.cell.take());
        Spot {
            lane: self.lane,
            at: self.at,
            cell: self.cell.insert(cell),
        }
    }
}

impl<'a, C> Spot<'a, C, C> {
    pub(in crate::depot::map::keyed) fn take(self) -> (C, Wide<'a, C>, At) {
        let taken = unsafe { ptr::read(self.cell) };
        let mut lane = self.lane;
        mem::forget(lane.lend().cell(self.at).take());
        (taken, lane, self.at)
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

impl<'a, C: Cell> Wide<'a, C> {
    pub(in crate::depot::map::keyed) fn mend(self, mut hole: At) -> Self {
        let mut lane = self;
        let mut next = hole;
        loop {
            next = lane.thin().at(next.0.wrapping_add(1));
            let Some(cell) = lane.thin().cell(next) else {
                return lane;
            };
            let home = cell.home() as usize;
            if next.0.wrapping_sub(home) & lane.mask > hole.0.wrapping_sub(home) & lane.mask {
                let to = ptr::from_mut(lane.lend().cell(hole));
                let from = lane.lend().cell(next);
                unsafe { ptr::copy_nonoverlapping(from, to, 1) };
                mem::forget(from.take());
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
    pub fn into_entry<Q: Key<C>>(
        self,
        key: Q,
    ) -> Entry<Occupied<'s, C, ()>, Vacant<'s, C, Q, ()>> {
        let lane = Wide {
            mask: self.rows.len().wrapping_sub(1),
            base: ptr::NonNull::from(self.rows).cast(),
            life: PhantomData,
        };
        lane.entry(key)
    }
}

impl<'a, C> Wide<'a, C> {
    fn entry<Q: Key<C>>(self, key: Q) -> Entry<Occupied<'a, C, ()>, Vacant<'a, C, Q, ()>> {
        match walk(self, &ByKey { key }) {
            Entry::Occupied((held, Met)) => Entry::Occupied(Occupied { len: (), held }),
            Entry::Vacant(free) => Entry::Vacant(Vacant { len: (), free, key }),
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
    assert!(size_of::<Spot<u64, u64>>() == size_of::<&[u64]>() + 2 * size_of::<usize>());
    assert!(size_of::<Spot<u64, Option<u64>>>() == size_of::<Spot<u64, u64>>());
    assert!(size_of::<At>() == size_of::<usize>());
    assert!(size_of::<Met>() == 0);
    assert!(size_of::<Option<Met>>() == size_of::<bool>());
};
