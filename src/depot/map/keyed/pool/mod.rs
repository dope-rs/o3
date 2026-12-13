use std::{convert::Infallible, marker::PhantomData, num::NonZero};

pub use held::Held;
pub use sided::Sided;
pub use sight::Sight;

use crate::{
    alloc,
    depot::{
        self,
        index::Initialized,
        map::{Entry, Plan},
    },
};

mod cut;
mod evict;
pub mod fifo;
mod held;
mod sided;
mod sight;

pub(in crate::depot::map::keyed) use cut::Cut;
pub(in crate::depot::map::keyed) use evict::Evict;

type Slotted<O, X> = depot::raw::Proof<(O, NonZero<u32>), Initialized<X>>;

type Record<O> = <<O as Owner>::Pool as Pool>::Record;
type Mark<O> = <<O as Owner>::Pool as Pool>::Mark;
type Handle<O> = <<O as Owner>::Pool as Handled>::Handle;

struct Slot<P> {
    slot: NonZero<u32>,
    pool: PhantomData<fn(P) -> P>,
}

pub struct Live<P: Pool>(Slot<P>);

pub struct Room<'a, P: Pool> {
    owner: &'a mut P,
    slot: NonZero<u32>,
}

pub struct Listed<P: Pool>(Slot<P>);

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

pub trait Pool: Sized {
    type Record;
    type Mark: Copy;
    fn limit(&self) -> usize;
    fn fill(room: Room<'_, Self>, record: Self::Record);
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
        Some(Sight::at(self, slot)?.view(self))
    }
}

pub struct Lodger<'a, P: Pool> {
    pool: &'a P,
    live: Live<P>,
}

pub trait Allot: Pool {
    fn room(&self) -> Option<NonZero<u32>>;
}

pub trait Planned: Pool {
    fn try_new(plan: Plan) -> Result<Self, alloc::Error>;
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
    fn mark(&self, slot: Live<Self>) -> Option<Self::Mark>;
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

    fn held(&mut self, slot: NonZero<u32>) -> Option<Held<'_, Self>>
    where
        Self: Cut + Sized,
    {
        let slot = self.pool().listed(slot)?.slot();
        Some(Held::of(self, slot))
    }
}

impl<P> Slot<P> {
    const fn new(slot: NonZero<u32>) -> Self {
        Self {
            slot,
            pool: PhantomData,
        }
    }
}

impl<P: Pool> Live<P> {
    pub fn project<X>(live: Slotted<&P, X>) -> &P::Record {
        let (pool, slot) = live.into_inner();
        pool.live(Self::new(slot))
    }

    pub(in crate::depot::map::keyed) const fn new(slot: NonZero<u32>) -> Self {
        Self(Slot::new(slot))
    }

    pub const fn slot(&self) -> NonZero<u32> {
        self.0.slot
    }
}

impl<'a, P: Pool> Lodger<'a, P> {
    pub const fn slot(&self) -> NonZero<u32> {
        self.live.slot()
    }

    pub fn get(&self) -> &'a P::Record {
        self.pool.live(Live::new(self.slot()))
    }
}

impl<'a, P: Handled> Lodger<'a, P> {
    pub fn exact(pool: &'a P, key: P::Handle) -> Option<Self> {
        let live = pool.exact(key)?.live();
        Some(Self { pool, live })
    }

    pub fn found(pool: &'a P, key: P::Handle) -> Option<Lodged<'a, P>> {
        Some(pool.found(key)?.view(pool))
    }

    pub fn key(&self) -> P::Handle {
        self.pool.key(Live::new(self.slot()))
    }
}

impl<P: Pool> Listed<P> {
    pub fn hold<X, O: Owner<Pool = P>>(live: Slotted<&mut O, X>) -> Held<'_, O> {
        let (owner, slot) = live.into_inner();
        Held::of(owner, slot)
    }

    pub(in crate::depot::map::keyed) const fn new(slot: NonZero<u32>) -> Self {
        Self(Slot::new(slot))
    }

    pub const fn slot(&self) -> NonZero<u32> {
        self.0.slot
    }

    pub(in crate::depot::map::keyed) const fn live(&self) -> Live<P> {
        Live::new(self.slot())
    }
}

impl<'a, P: Pool> Room<'a, P> {
    pub(in crate::depot::map::keyed) const fn new(owner: &'a mut P, slot: NonZero<u32>) -> Self {
        Self { owner, slot }
    }

    pub fn into_parts(self) -> (&'a mut P, NonZero<u32>) {
        (self.owner, self.slot)
    }
}

const _: () = {
    assert!(
        size_of::<Lodger<'_, crate::depot::map::keyed::Dense<u64>>>() == 2 * size_of::<usize>()
    );
    assert!(size_of::<Lodging>() == 1);
    assert!(size_of::<Lodging<()>>() == 1);
};
