use std::{convert::Infallible, marker::PhantomData, num::NonZero};

pub use held::Held;
pub use loose::Loose;
pub use sided::Sided;

use crate::{
    alloc,
    depot::map::{Entry, Plan},
};

mod held;
mod loose;
mod sided;

pub struct Live<P: Pool> {
    slot: NonZero<u32>,
    pool: PhantomData<fn(P) -> P>,
}

pub struct Room<P: Pool> {
    slot: NonZero<u32>,
    pool: PhantomData<fn(P) -> P>,
}

pub struct Listed<P: Pool> {
    slot: NonZero<u32>,
    pool: PhantomData<fn(P) -> P>,
}

#[must_use]
pub struct Permit<P: Pool> {
    pool: PhantomData<fn(P) -> P>,
}

pub struct Gone<P: Pool> {
    pub record: P::Record,
    pub moved: Option<NonZero<u32>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lodging<L = Infallible> {
    Absent,
    Listed,
    Parked(L),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Outside;

pub trait Pool: Sized {
    type Record;
    type Mark: Copy;
    fn limit(&self) -> usize;
    fn fill(&mut self, room: Room<Self>, record: Self::Record);
    fn live(&self, slot: Live<Self>) -> &Self::Record;
    fn live_mut(&mut self, slot: Live<Self>) -> &mut Self::Record;
    fn take(&mut self, slot: Live<Self>) -> Gone<Self>;
    fn seen(&self, slot: NonZero<u32>) -> Lodging<Self::Mark>;

    fn shed(&mut self, slot: Live<Self>) -> Option<NonZero<u32>> {
        self.take(slot).moved
    }

    fn listed(&self, slot: NonZero<u32>) -> Option<Listed<Self>> {
        match self.seen(slot) {
            Lodging::Listed => Some(Listed::new(slot)),
            Lodging::Parked(_) | Lodging::Absent => None,
        }
    }

    fn lodged(&self, slot: NonZero<u32>) -> Option<Lodged<'_, Self>> {
        let live = Live::new(slot);
        match self.seen(slot) {
            Lodging::Listed => Some(Entry::Occupied(Lodger { pool: self, live })),
            Lodging::Parked(mark) => Some(Entry::Vacant((Lodger { pool: self, live }, mark))),
            Lodging::Absent => None,
        }
    }
}

pub struct Sight<P: Pool> {
    pub(in crate::depot::map::keyed) live: Live<P>,
    pub(in crate::depot::map::keyed) mark: Option<P::Mark>,
}

pub struct Lodger<'a, P: Pool> {
    pool: &'a P,
    live: Live<P>,
}

pub trait Allot: Pool {
    fn room(&self) -> Option<NonZero<u32>>;
}

pub trait Named: Pool {
    fn named(&self, slot: NonZero<u32>) -> Result<Entry<(), ()>, Outside>;
}

pub trait Planned: Pool {
    fn try_new(plan: Plan) -> Result<Self, alloc::Error>;
}

pub trait Clear: Pool {
    fn clear(&mut self);
}

pub trait Steady: Pool {}

pub trait Split: Pool {
    type Side<'a>
    where
        Self: 'a;
    fn split(&mut self, slot: Live<Self>) -> (&mut Self::Record, Self::Side<'_>);
}

type Lodged<'a, P> = Entry<Lodger<'a, P>, (Lodger<'a, P>, <P as Pool>::Mark)>;

pub trait Handled: Steady {
    type Handle: Copy;
    fn slot(key: Self::Handle) -> Option<NonZero<u32>>;
    fn key(&self, slot: Live<Self>) -> Self::Handle;
    fn exact(&self, key: Self::Handle) -> Option<Listed<Self>>;
    fn found(&self, key: Self::Handle) -> Option<Sight<Self>>;
}

pub trait Park: Steady {
    fn park(&mut self, slot: Live<Self>, mark: Self::Mark);
    fn list(&mut self, slot: Live<Self>);
    fn set(&mut self, slot: Live<Self>, mark: Self::Mark);

    fn parked(&self, slot: NonZero<u32>) -> Option<Self::Mark> {
        match self.seen(slot) {
            Lodging::Parked(mark) => Some(mark),
            Lodging::Listed | Lodging::Absent => None,
        }
    }
}

pub trait Owner {
    type Pool: Pool;
    fn pool(&self) -> &Self::Pool;
    fn pool_mut(&mut self) -> &mut Self::Pool;
}

pub trait Cut: Owner {
    fn cut(&mut self, slot: Listed<Self::Pool>);
    fn take(&mut self, slot: Live<Self::Pool>) -> <Self::Pool as Pool>::Record;
    fn shed(&mut self, slot: Live<Self::Pool>);
}

impl<P: Pool> Live<P> {
    pub(in crate::depot::map::keyed) const fn new(slot: NonZero<u32>) -> Self {
        Self {
            slot,
            pool: PhantomData,
        }
    }

    pub const fn slot(&self) -> NonZero<u32> {
        self.slot
    }
}

impl<'a, P: Pool> Lodger<'a, P> {
    pub const fn slot(&self) -> NonZero<u32> {
        self.live.slot
    }

    pub fn get(&self) -> &'a P::Record {
        self.pool.live(Live::new(self.live.slot))
    }
}

impl<'a, P: Handled> Lodger<'a, P> {
    pub fn exact(pool: &'a P, key: P::Handle) -> Option<Self> {
        let live = pool.exact(key)?.live();
        Some(Self { pool, live })
    }

    pub fn found(pool: &'a P, key: P::Handle) -> Option<Lodged<'a, P>> {
        let Sight { live, mark } = pool.found(key)?;
        let view = Self { pool, live };
        Some(match mark {
            None => Entry::Occupied(view),
            Some(mark) => Entry::Vacant((view, mark)),
        })
    }

    pub fn key(&self) -> P::Handle {
        self.pool.key(Live::new(self.live.slot))
    }
}

impl<P: Pool> Listed<P> {
    pub(in crate::depot::map::keyed) const fn new(slot: NonZero<u32>) -> Self {
        Self {
            slot,
            pool: PhantomData,
        }
    }

    pub const fn slot(&self) -> NonZero<u32> {
        self.slot
    }

    pub(in crate::depot::map::keyed) const fn live(&self) -> Live<P> {
        Live::new(self.slot)
    }
}

impl<P: Pool> Room<P> {
    pub(in crate::depot::map::keyed) const fn new(slot: NonZero<u32>) -> Self {
        Self {
            slot,
            pool: PhantomData,
        }
    }

    pub(in crate::depot::map::keyed) fn of(pool: &P) -> Option<Self>
    where
        P: Allot,
    {
        Some(Self::new(pool.room()?))
    }

    pub const fn slot(&self) -> NonZero<u32> {
        self.slot
    }
}

impl<P: Pool> Permit<P> {
    pub(in crate::depot::map::keyed) const fn new() -> Self {
        Self { pool: PhantomData }
    }
}

const _: () = {
    assert!(size_of::<Outside>() == 0);
    assert!(size_of::<Lodger<'_, crate::depot::map::keyed::Dense<u64>>>() == 2 * size_of::<usize>());
    assert!(size_of::<Lodging>() == 1);
    assert!(size_of::<Lodging<()>>() == 1);
};
