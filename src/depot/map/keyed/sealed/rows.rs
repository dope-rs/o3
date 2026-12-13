use crate::{
    alloc::{self, array},
    base::num::{Generation, Step, bounded},
    depot::{
        capacity::{Count, Reason},
        map::{
            Plan,
            keyed::{
                Sealed, Selected,
                pool::{
                    Allot, Gone, Handled, Listed, Live, Lodging, Planned, Pool, Room, Sight, Steady,
                },
            },
        },
        queue::links::Index,
    },
};
use std::{
    convert::Infallible,
    marker::PhantomData,
    mem::{self, MaybeUninit},
    num::NonZero,
};

pub(in crate::depot::map::keyed) trait Link:
    Sealed + Copy + Eq
{
    type Key;
    fn live(key: Self::Key) -> Self;
    fn free(index: u32) -> Self;
    fn next(self) -> u32;
    fn is_live(self) -> bool;
}

impl Link for u32 {
    type Key = ();

    fn live((): ()) -> Self {
        Self::MAX
    }

    fn free(index: u32) -> Self {
        index
    }

    fn next(self) -> u32 {
        self
    }

    fn is_live(self) -> bool {
        self == Self::MAX
    }
}

impl Link for u64 {
    type Key = bounded::U64<0, { u64::MAX >> 2 }>;

    fn live(key: Self::Key) -> Self {
        key.get()
    }

    fn free(index: u32) -> Self {
        1 << 63 | u64::from(index)
    }

    fn next(self) -> u32 {
        self as u32
    }

    fn is_live(self) -> bool {
        self >> 63 == 0
    }
}

struct Slot<T, G, N = u32> {
    epoch: G,
    next: N,
    value: MaybeUninit<T>,
}

struct State {
    free: Option<Index>,
    built: Count,
    spare: Count,
}

impl State {
    const fn new(spare: Count) -> Self {
        Self {
            free: None,
            built: Count::EMPTY,
            spare,
        }
    }
}

pub(in crate::depot::map::keyed) struct Rows<T, G: Step, N: Link = u32> {
    slots: array::raw::Block<MaybeUninit<Slot<T, G, N>>, Count, State>,
}

pub(in crate::depot::map::keyed) struct Vacancy(Index);

impl<T, G: Step, N: Link> Rows<T, G, N> {
    pub(in crate::depot::map::keyed) const SLOT_SIZE: usize = size_of::<Slot<T, G, N>>();

    pub(in crate::depot::map::keyed) const fn empty() -> Self {
        Self {
            slots: array::raw::Block::empty(State::new(Count::EMPTY)),
        }
    }

    pub(in crate::depot::map::keyed) fn try_new(limit: Count) -> Result<Self, alloc::Error> {
        Ok(Self {
            slots: array::raw::Block::try_new(limit, State::new(limit))?,
        })
    }

    pub(in crate::depot::map::keyed) const fn available(&self) -> Count {
        self.slots.state().spare
    }

    pub(in crate::depot::map::keyed) const fn capacity(&self) -> Count {
        *self.slots.extent()
    }

    const fn built(&self) -> Count {
        self.slots.state().built
    }

    pub(in crate::depot::map::keyed) fn at(
        &self,
        index: Index,
        key: Option<N::Key>,
    ) -> Option<(G, &T, N)> {
        let (_, epoch, value, next) = self.select(index.raw(), key)?;
        Some((epoch, value, next))
    }

    pub(in crate::depot::map::keyed) fn select(
        &self,
        raw: u32,
        key: Option<N::Key>,
    ) -> Option<(Index, G, &T, N)> {
        if raw >= self.built().raw() {
            return None;
        }
        // SAFETY: the built prefix excludes the sentinel and has initialized headers.
        let index = unsafe { Index::new_raw(raw) };
        let slot = unsafe { (&*self.slots.as_ptr().add(index.get())).assume_init_ref() };
        let live = match key {
            Some(key) => slot.next == N::live(key),
            None => slot.next.is_live(),
        };
        if !live {
            return None;
        }
        Some((
            index,
            slot.epoch,
            unsafe { slot.value.assume_init_ref() },
            slot.next,
        ))
    }

    pub(in crate::depot::map::keyed) fn project(live: Selected<&Self>) -> (G, &T) {
        let (epoch, value, _) = Self::stamped(live);
        (epoch, value)
    }

    pub(in crate::depot::map::keyed) fn stamped(Selected(rows, at): Selected<&Self>) -> (G, &T, N) {
        let slot = unsafe { (&*rows.slots.as_ptr().add(at.get())).assume_init_ref() };
        (
            slot.epoch,
            unsafe { slot.value.assume_init_ref() },
            slot.next,
        )
    }

    pub(in crate::depot::map::keyed) fn update(Selected(rows, at): Selected<&mut Self>) -> &mut T {
        let slot = unsafe { (&mut *rows.slots.as_mut_ptr().add(at.get())).assume_init_mut() };
        unsafe { slot.value.assume_init_mut() }
    }

    pub(in crate::depot::map::keyed) fn probe(&self) -> Option<Vacancy> {
        if let Some(index) = self.slots.state().free {
            return Some(Vacancy(index));
        }
        let built = self.built().raw();
        (built < self.capacity().raw())
            .then(|| Vacancy(Index::from(NonZero::<u32>::MIN.saturating_add(built))))
    }

    pub(in crate::depot::map::keyed) fn take(live: Selected<&mut Self>) -> T {
        unsafe { Self::retire(live).assume_init_read() }
    }

    pub(in crate::depot::map::keyed) fn discard(live: Selected<&mut Self>) {
        unsafe { Self::retire(live).assume_init_drop() };
    }

    fn retire(Selected(rows, at): Selected<&mut Self>) -> &mut MaybeUninit<T> {
        let (state, slots) = rows.slots.parts_mut();
        let slot = unsafe { (&mut *slots.as_mut_ptr().add(at.get())).assume_init_mut() };
        slot.next = N::free(match slot.epoch.next() {
            Some(epoch) => {
                slot.epoch = epoch;
                state.spare = Count::new(state.spare.raw() + 1);
                match state.free.replace(at) {
                    Some(next) => next.raw(),
                    None => at.raw(),
                }
            }
            None => at.raw(),
        });
        &mut slot.value
    }
}

impl<T, G: Step, N: Link> Drop for Rows<T, G, N> {
    fn drop(&mut self) {
        if mem::needs_drop::<T>() {
            for index in 0..self.built().get() {
                let slot = unsafe { (&mut *self.slots.as_mut_ptr().add(index)).assume_init_mut() };
                if slot.next.is_live() {
                    unsafe { slot.value.assume_init_drop() };
                }
            }
        }
    }
}

impl Vacancy {
    pub(in crate::depot::map::keyed) fn index(&self) -> Index {
        self.0
    }

    pub(in crate::depot::map::keyed) fn store<T, G: Step, N: Link>(
        self,
        rows: &mut Rows<T, G, N>,
        key: N::Key,
        value: T,
    ) -> Index {
        let index = self.0;
        let (state, slots) = rows.slots.parts_mut();
        let target = unsafe { &mut *slots.as_mut_ptr().add(index.get()) };
        let slot = if state.free.is_none() {
            state.built = Count::new(index.position().get());
            target.write(Slot {
                epoch: G::INITIAL,
                next: N::live(key),
                value: MaybeUninit::uninit(),
            })
        } else {
            let slot = unsafe { target.assume_init_mut() };
            let next = slot.next.next();
            state.free = if next == index.raw() {
                None
            } else {
                Some(unsafe { Index::new_raw(next) })
            };
            slot.next = N::live(key);
            slot
        };
        state.spare = Count::new(state.spare.raw() - 1);
        slot.value.write(value);
        index
    }
}

const _: () = {
    assert!(size_of::<Rows<(), Generation>>() == 3 * size_of::<usize>());
    assert!(size_of::<Vacancy>() == 4);
};

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Grip<const MAX: u32>(NonZero<u64>);

pub struct Chain<T, const MAX: u32> {
    rows: Rows<T, Generation<MAX>>,
}

impl<const MAX: u32> Grip<MAX> {
    pub(in crate::depot::map::keyed) fn new(slot: NonZero<u32>, epoch: Generation<MAX>) -> Self {
        Self(NonZero::<u64>::from(slot) | (u64::from(epoch.get()) << 32))
    }

    pub const fn from_raw(raw: NonZero<u64>) -> Option<Self> {
        if raw.get() as u32 != 0 && (raw.get() >> 32) as u32 <= MAX {
            Some(Self(raw))
        } else {
            None
        }
    }

    pub const fn raw(self) -> NonZero<u64> {
        self.0
    }

    pub(in crate::depot::map::keyed) fn slot(self) -> NonZero<u32> {
        unsafe { NonZero::new_unchecked(self.0.get() as u32) }
    }
}

impl<T, const MAX: u32> Chain<T, MAX> {
    pub const fn spare(&self) -> usize {
        self.rows.available().get()
    }
}

impl<T, const MAX: u32> Planned for Chain<T, MAX> {
    fn try_new(plan: Plan) -> Result<Self, alloc::Error> {
        Ok(Self {
            rows: Rows::try_new(plan.capacity())?,
        })
    }
}

impl<T, const MAX: u32> Pool for Chain<T, MAX> {
    type Record = T;
    type Mark = Infallible;

    fn limit(&self) -> usize {
        self.rows.capacity().get()
    }

    fn fill(room: Room<'_, Self>, record: T) {
        let (owner, slot) = room.into_parts();
        Vacancy(slot.into()).store(&mut owner.rows, (), record);
    }

    fn live(&self, slot: Live<Self>) -> &T {
        Rows::project(Selected(&self.rows, slot.slot().into())).1
    }

    fn live_mut(&mut self, slot: Live<Self>) -> &mut T {
        Rows::update(Selected(&mut self.rows, slot.slot().into()))
    }

    fn take(&mut self, slot: Live<Self>) -> Gone<Self> {
        let record = Rows::take(Selected(&mut self.rows, slot.slot().into()));
        Gone {
            record,
            moved: None,
        }
    }

    fn seen(&self, slot: NonZero<u32>) -> Lodging {
        match self.rows.at(slot.into(), None) {
            Some(_) => Lodging::Listed,
            None => Lodging::Absent,
        }
    }
}

impl<T, const MAX: u32> Steady for Chain<T, MAX> {}

impl<T, const MAX: u32> Allot for Chain<T, MAX> {
    fn room(&self) -> Option<NonZero<u32>> {
        Some(self.rows.probe()?.index().position())
    }
}

impl<T, const MAX: u32> Handled for Chain<T, MAX> {
    type Handle = Grip<MAX>;

    fn slot(key: Grip<MAX>) -> Option<NonZero<u32>> {
        Some(key.slot())
    }

    fn key(&self, slot: Live<Self>) -> Grip<MAX> {
        let index = slot.slot();
        let stamp = Rows::project(Selected(&self.rows, index.into())).0;
        Grip::new(index, stamp)
    }

    fn exact(&self, key: Grip<MAX>) -> Option<Listed<Self>> {
        let slot = key.slot();
        let (stamp, _, _) = self.rows.at(slot.into(), None)?;
        if stamp.get() == (key.0.get() >> 32) as u32 {
            Some(Listed::new(slot))
        } else {
            None
        }
    }

    fn found(&self, key: Grip<MAX>) -> Option<Sight<Self>> {
        Some(Sight {
            live: self.exact(key)?.live(),
            mark: None,
        })
    }
}

const _: () = {
    assert!(Rows::<[u64; 3], Generation>::SLOT_SIZE == 32);
    assert!(size_of::<Option<Grip<{ u32::MAX >> 1 }>>>() == 8);
    assert!(size_of::<Sight<Chain<u64, 1>>>() == 4);
};

#[must_use]
pub struct Growth<'a, T, G: Step, Tag> {
    rows: &'a mut Rows<T, G>,
    spare: array::raw::Block<MaybeUninit<Slot<T, G>>, Count>,
    tag: PhantomData<*mut Tag>,
}

impl<'a, T, G: Step, Tag> Growth<'a, T, G, Tag> {
    pub(in crate::depot::map::keyed) fn try_new(
        rows: &'a mut Rows<T, G>,
        required: usize,
        limit: Count,
        floor: NonZero<u32>,
    ) -> Result<Self, Reason> {
        let target = Count::geometric(rows.capacity().get(), required, limit.get(), floor)
            .ok_or(Reason::Full)?;
        let spare =
            array::raw::Block::try_new(Count::new(target.get()), ()).map_err(Reason::Allocation)?;
        Ok(Self {
            rows,
            spare,
            tag: PhantomData,
        })
    }

    pub fn commit(self) {
        let delta = self.spare.extent().raw() - self.rows.capacity().raw();
        let built = self.rows.built().get();
        // SAFETY: the exclusive rows own the entire built prefix. The fresh block is
        // larger and disjoint. Each slot keeps its index, links and initialization.
        unsafe { self.rows.slots.relocate(self.spare, [(0, 0, built)]) };
        let state = self.rows.slots.state_mut();
        state.spare = Count::new(state.spare.raw() + delta);
    }
}
