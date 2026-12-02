//! Fixed-domain resident values scheduled through an insertion-ordered round-robin
//! lane ring.

use std::{cell, convert::Infallible, marker, mem, num, ptr};

use crate::{
    alloc,
    base::marker::ThreadBound,
    depot::{
        self, capacity,
        queue::{links, round},
    },
};
pub(super) use grant::Grant;

pub mod fifo;
mod grant;
pub mod handoff;
pub mod raw;

/// The destination lane and exact cause of a rejected registration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "a rejected registration must be handled"]
pub enum Reject<P = Infallible> {
    Active { index: usize },
    Draining { index: usize },
    Full { index: usize },
    GrantPending { index: P },
}

/// A lane extent fixed by the storage constructor.
#[derive(Clone, Copy)]
pub struct Fixed<const N: usize>;

/// The immutable lane extent retained by its storage type.
pub trait Extent {
    fn count(self) -> num::NonZero<usize>;
}

impl Extent for num::NonZero<usize> {
    fn count(self) -> num::NonZero<usize> {
        self
    }
}

impl<const N: usize> Extent for Fixed<N> {
    fn count(self) -> num::NonZero<usize> {
        const { assert!(N > 0 && N <= u32::MAX as usize) };
        num::NonZero::<usize>::MIN.saturating_add(N - 1)
    }
}

/// Exact failed indexed lookup against one resident extent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bounds<N> {
    pub index: usize,
    pub len: N,
}

impl<N> Bounds<N> {
    pub const fn new(index: usize, len: N) -> Self {
        Self { index, len }
    }
}

/// Exact failure to build one resident lane store.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Capacity(capacity::Error),
    Exhausted(alloc::Exhausted),
    Overflow(alloc::Overflow),
}

impl From<alloc::Error> for Error {
    fn from(error: alloc::Error) -> Self {
        match error {
            alloc::Error::Exhausted => Self::Exhausted(alloc::Exhausted),
            alloc::Error::Overflow => Self::Overflow(alloc::Overflow),
        }
    }
}

#[derive(Debug)]
#[repr(C)]
pub(in crate::depot::queue) struct Capacity<T, L = num::NonZero<usize>, E = ()> {
    count: capacity::Count,
    lanes: num::NonZero<u32>,
    ownership: marker::PhantomData<(
        depot::raw::Node<T>,
        depot::raw::Node<links::raw::Chain>,
        L,
        E,
    )>,
}

impl<T, L> Capacity<T, L> {
    fn new(capacity: usize, lanes: L) -> Result<Self, Error>
    where
        L: Extent,
    {
        let count = capacity::Count::try_from(capacity).map_err(Error::Capacity)?;
        let lanes = capacity::Count::try_nonzero(lanes.count()).map_err(Error::Capacity)?;
        Self::try_layout(count, lanes).map_err(Error::Overflow)
    }

    const fn lanes(&self) -> num::NonZero<u32> {
        self.lanes
    }
}

impl<T, L, E> Capacity<T, L, E> {
    pub(in crate::depot::queue) fn try_layout(
        count: capacity::Count,
        lanes: num::NonZero<u32>,
    ) -> Result<Self, alloc::Overflow> {
        alloc::raw::Bundle::try_layout::<Self>(count.get(), lanes.get() as usize)?;
        Ok(Self {
            count,
            lanes,
            ownership: marker::PhantomData,
        })
    }
}

// SAFETY: `try_layout` admits both extents against this exact Bundle layout once;
// the retained count and lane count remain unchanged through allocation.
unsafe impl<T, L, E> alloc::raw::Shape for Capacity<T, L, E> {
    type Root = depot::raw::Node<T>;
    type Tail = depot::raw::Node<links::raw::Chain>;
    type Extra = E;
    type Last = ();

    fn len(&self) -> usize {
        self.count.get()
    }

    fn tail_len(&self) -> usize {
        self.lanes.get() as usize
    }
}

#[derive(Clone, Copy)]
struct Key {
    index: links::Index,
    lane: links::Index,
}

/// A lane borrowed from the store that admitted its position.
pub struct Lane<'a, T> {
    owner: &'a T,
    index: links::Index,
}

impl<T> Clone for Lane<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Lane<'_, T> {}

type Storage<T, L> = alloc::raw::Block<Capacity<T, L>, (), (), depot::raw::Node<T>>;

/// Stable resident values partitioned among FIFO lanes and an active ring.
pub struct Lanes<W, L = num::NonZero<usize>, G = Infallible, P = Infallible> {
    storage: Storage<raw::Entry<W, G>, L>,
    thread: marker::PhantomData<(ThreadBound, P)>,
    round: links::Cycle,
    free: links::Free,
    draining: cell::Cell<bool>,
}

impl<W, L, G, P> Lanes<W, L, G, P> {
    pub fn try_new(capacity: usize, lanes: L) -> Result<Self, Error>
    where
        L: Extent,
    {
        let extent = Capacity::new(capacity, lanes)?;
        let capacity = alloc::raw::Shape::len(&extent);
        let storage = alloc::raw::Uninit::try_from_fn(
            extent,
            (),
            |index| {
                let next = index + 1;
                let next = if capacity > next {
                    next as u32
                } else {
                    u32::MAX
                };
                depot::raw::Node::vacant(raw::Entry::default(), index as u32, next)
            },
            |index| depot::raw::Node::vacant(links::raw::Chain::new(), index as u32, u32::MAX),
        )
        .map_err(Error::Exhausted)?;
        Ok(Self {
            storage,
            thread: marker::PhantomData,
            round: links::Cycle::new(),
            free: links::Free::seeded(capacity),
            draining: cell::Cell::new(false),
        })
    }

    fn try_at(&self, index: usize) -> Result<links::Index, Bounds<num::NonZero<u32>>> {
        let lanes = self.storage.extent().lanes();
        if index >= lanes.get() as usize {
            return Err(Bounds::new(index, lanes));
        }
        // SAFETY: this original u32 lane extent proves the tail bound and excludes END.
        Ok(unsafe { links::Index::new_usize(index) })
    }

    fn take<const ROTATE: bool>(&self) -> Option<W> {
        let lane = Lane {
            owner: self,
            index: self.round.first()?,
        };
        // SAFETY: this exact active front proves a reciprocal nonempty lane.
        let vacant = round::Join::active::<ROTATE>(unsafe { depot::raw::Proof::new(lane.join()) });
        // SAFETY: the removed hook belongs to this owner's immutable entry extent.
        let entry = unsafe { raw::View::new(self.storage.as_ref(), vacant.index()) };
        vacant.idle();
        // SAFETY: removing the front transfers its initialized wake exactly once.
        Some(unsafe { entry.take() })
    }

    pub fn has_waiters(&self) -> bool {
        !self.round.is_empty()
    }

    pub fn begin_drain(&self) {
        self.draining.set(true);
    }

    pub fn is_draining(&self) -> bool {
        self.draining.get()
    }

    /// Takes the next value in drain order and ends draining at quiescence.
    #[must_use = "a drained item remains caller-owned"]
    pub fn drain_next(&self) -> Option<W> {
        if !self.draining.get() {
            return None;
        }
        let next = self.take::<false>();
        if next.is_none() {
            self.draining.set(false);
        }
        next
    }
}

impl<W, L> Lanes<W, L> {
    /// Borrows lane zero, retained by every constructor's nonzero extent.
    pub fn first(&self) -> Lane<'_, Self> {
        Lane {
            owner: self,
            index: links::Index::from(num::NonZero::<u32>::MIN),
        }
    }

    pub fn take_next(&self) -> Option<W> {
        if self.is_draining() {
            return None;
        }
        self.take::<true>()
    }
}

impl<W> Lanes<W> {
    pub fn try_lane(&self, index: usize) -> Result<Lane<'_, Self>, Bounds<num::NonZero<u32>>> {
        Ok(Lane {
            owner: self,
            index: self.try_at(index)?,
        })
    }

    /// Creates one FIFO and borrows its source under a fresh invariant scope.
    pub fn try_with<S, R>(
        capacity: usize,
        lanes: num::NonZero<usize>,
        source: S,
        run: impl for<'scope> FnOnce(&'scope S, Lanes<W, fifo::Scope<'scope>>) -> R,
    ) -> Result<R, Error> {
        let scope = fifo::Scope {
            lanes,
            brand: marker::PhantomData,
        };
        let fifo = Lanes::try_new(capacity, scope)?;
        Ok(run(&source, fifo))
    }

    /// Borrows a lane in this exact owner's immutable lane extent.
    pub fn lane<'a>(
        source: depot::raw::Proof<(&'a Self, usize), capacity::Physical>,
    ) -> Lane<'a, Self> {
        let (owner, index) = source.into_inner();
        // SAFETY: the physical lane proof retains this owner's admitted u32 extent.
        Lane {
            owner,
            index: unsafe { links::Index::new_usize(index) },
        }
    }
}

impl<'scope, W> Lanes<W, fifo::Scope<'scope>> {
    pub fn try_index(
        &self,
        index: usize,
    ) -> Result<fifo::Index<'scope>, Bounds<num::NonZero<u32>>> {
        Ok(fifo::Index {
            position: self.try_at(index)?.position(),
            brand: marker::PhantomData,
        })
    }

    /// Borrows a lane admitted by this scope's only FIFO.
    pub fn lane(&self, index: fifo::Index<'scope>) -> Lane<'_, Self> {
        Lane {
            owner: self,
            index: links::Index::from(index.position),
        }
    }
}

impl<W, G, P, const N: usize> Lanes<W, Fixed<N>, G, P> {
    pub fn lane<const I: usize>(&self) -> Lane<'_, Self> {
        const { assert!(I < N && N <= u32::MAX as usize) };
        Lane {
            owner: self,
            index: links::Index::from(num::NonZero::<u32>::MIN.saturating_add(I as u32)),
        }
    }
}

impl<'a, W, L, G, P> Lane<'a, Lanes<W, L, G, P>> {
    fn join(
        self,
    ) -> round::Join<'a, [depot::raw::Node<raw::Entry<W, G>>], [depot::raw::Node<links::raw::Chain>]>
    {
        let lanes = self.owner.storage.tail();
        // SAFETY: this private lane retains its owner's immutable admitted extent.
        let lane = unsafe { raw::View::new(lanes, self.index) };
        round::Join {
            hooks: self.owner.storage.as_ref(),
            lanes,
            entries: lane.into_ref(),
            active: &self.owner.round,
            index: self.index,
        }
    }

    fn pop<const PARK: bool>(self) -> Option<&'a raw::Entry<W, G>> {
        // SAFETY: the admitted lane retains its reciprocal FIFO and exact active ring.
        let vacant = round::Join::pop(unsafe { depot::raw::Proof::new(self.join()) })?;
        // SAFETY: this removed hook belongs to the lane's original store.
        let entry =
            unsafe { raw::View::new(self.owner.storage.as_ref(), vacant.index()) }.into_ref();
        if PARK {
            vacant.park();
        } else {
            vacant.idle();
        }
        Some(entry)
    }

    #[must_use = "a taken item remains caller-owned"]
    pub fn take_one(self) -> Option<W> {
        let entry = self.pop::<false>()?;
        // SAFETY: pop detached one initialized wake; its registration retains the slot.
        Some(unsafe { entry.take() })
    }
}

impl<'a, W, L, G, P: Grant> Lane<'a, Lanes<W, L, G, P>> {
    pub fn try_keep(self, slot: &mut Lease<'a, W, L, G, P>, value: W) -> Result<(), Reject<P>>
    where
        W: Copy,
    {
        let index = self.index.get();
        if self.owner.is_draining() {
            return Err(Reject::Draining { index });
        }
        let view = match slot.active.as_mut() {
            Some((owner, key)) => {
                let same = ptr::eq(*owner, self.owner);
                // SAFETY: the active lease retains this exact owner's resident entry.
                let view = unsafe { raw::View::new(owner.storage.as_ref(), key.index) };
                let linked = same && key.index.is_linked(view.hook());
                if !linked && let Some(index) = view.grant_index(index) {
                    return Err(Reject::GrantPending { index });
                }
                if !same {
                    return Err(Reject::Active { index });
                }
                let previous = linked.then_some(key.lane);
                if previous != Some(self.index) {
                    self.push(view, previous);
                    key.lane = self.index;
                }
                view
            }
            None => {
                // SAFETY: the free list and nodes share this owner's immutable extent.
                let view =
                    unsafe { raw::View::acquire(&self.owner.free, self.owner.storage.as_ref()) }
                        .ok_or(Reject::Full { index })?;
                self.push(view, None);
                slot.active = Some((
                    self.owner,
                    Key {
                        index: *view.key(),
                        lane: self.index,
                    },
                ));
                view
            }
        };
        view.initialize(value);
        Ok(())
    }

    fn push(self, view: raw::View<'_, raw::Entry<W, G>>, previous: Option<links::Index>) {
        let vacant = match previous {
            Some(index) => {
                let lane = Lane {
                    owner: self.owner,
                    index,
                };
                // SAFETY: the lease retains this resident's exact lane membership.
                round::Join::remove(unsafe { depot::raw::Proof::new((lane.join(), *view.key())) })
            }
            // SAFETY: a new or rearmed lease owns its detached hook outside every list.
            None => unsafe { view.detached() },
        };
        // SAFETY: both the detached hook and destination belong to this lease's owner.
        round::Join::push(unsafe { depot::raw::Proof::new((self.join(), vacant)) });
    }
}

impl<W, L, G> Lane<'_, Lanes<W, L, G, usize>> {
    pub fn offer_one(self, grant: G) -> handoff::Offer<W, G> {
        if self.owner.is_draining() {
            return handoff::Offer::Draining(grant);
        }
        let Some(entry) = self.pop::<true>() else {
            return handoff::Offer::Empty(grant);
        };
        // SAFETY: park unlinked the initialized wake. Install its grant before returning.
        let value = unsafe { entry.take() };
        entry.write_grant(grant);
        handoff::Offer::Value(value)
    }

    pub fn is_empty(self) -> bool {
        let lanes = self.owner.storage.tail();
        // SAFETY: this lane retains its owner's immutable admitted extent.
        unsafe { raw::View::new(lanes, self.index) }.is_empty()
    }
}

type Binding<'a, W, L, G, P> = (&'a Lanes<W, L, G, P>, Key);

/// Two-word ownership of one slot in an exactly borrowed target.
/// The invariant reference retains the original registration lifetime and !Sync.
#[repr(transparent)]
pub struct Lease<'a, W, L = num::NonZero<usize>, G = Infallible, P: Grant = Infallible> {
    active: Option<Binding<'a, W, L, G, P>>,
    target: marker::PhantomData<cell::Cell<Binding<'a, W, L, G, P>>>,
}

impl<'a, W, L, G, P: Grant> Lease<'a, W, L, G, P> {
    pub const fn new() -> Self {
        Self {
            active: None,
            target: marker::PhantomData,
        }
    }

    fn remove(owner: &'a Lanes<W, L, G, P>, key: Key) -> handoff::Cancel<&'a raw::Entry<W, G>> {
        // SAFETY: the active lease retains this exact owner's resident entry.
        let view = unsafe { raw::View::new(owner.storage.as_ref(), key.index) };
        let (vacant, result) = if key.index.is_linked(view.hook()) {
            let lane = Lane {
                owner,
                index: key.lane,
            };
            // SAFETY: the lease retains this exact resident's current lane membership.
            let vacant =
                round::Join::remove(unsafe { depot::raw::Proof::new((lane.join(), key.index)) });
            (vacant, handoff::Cancel::Wake)
        } else {
            let result = if view.grant_index::<P>(key.lane.get()).is_some() {
                handoff::Cancel::Grant(&**view.into_ref())
            } else {
                handoff::Cancel::Empty
            };
            // SAFETY: the unlinked lease owns this hook outside the FIFO and free list.
            (unsafe { view.detached() }, result)
        };
        owner.free.recycle(vacant);
        result
    }
}

impl<W, L, G, P: Grant> Default for Lease<'_, W, L, G, P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<W, L, G, P: Grant> Drop for Lease<'_, W, L, G, P> {
    fn drop(&mut self) {
        if let Some((owner, key)) = self.active
            && let handoff::Cancel::Grant(entry) = Self::remove(owner, key)
        {
            // SAFETY: this lease owns the parked grant. Move it before Drop can reenter.
            drop(unsafe { entry.take_grant() });
        }
    }
}

impl<W, L> Lease<'_, W, L> {
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// Retires this slot; a taken value hands off to the next value in its lane.
    /// Draining retires without taking a successor.
    pub fn cancel(&mut self) -> Option<W> {
        let (owner, key) = self.active.take()?;
        if matches!(Self::remove(owner, key), handoff::Cancel::Empty) && !owner.is_draining() {
            return Lane {
                owner,
                index: key.lane,
            }
            .take_one();
        }
        None
    }
}

impl<W, L, G> Lease<'_, W, L, G, usize> {
    /// Cancels this registration and returns any delivered grant.
    pub fn cancel(&mut self) -> handoff::Cancel<G> {
        let Some((owner, key)) = self.active.take() else {
            return handoff::Cancel::Empty;
        };
        match Self::remove(owner, key) {
            handoff::Cancel::Wake => handoff::Cancel::Wake,
            // SAFETY: removing the parked registration returned its initialized grant.
            handoff::Cancel::Grant(entry) => handoff::Cancel::Grant(unsafe { entry.take_grant() }),
            handoff::Cancel::Empty => handoff::Cancel::Empty,
        }
    }

    pub fn take_grant(&mut self) -> handoff::Grant<G> {
        let Some((owner, key)) = self.active else {
            return handoff::Grant::Empty;
        };
        // SAFETY: this active lease retains its exact original resident entry.
        let view = unsafe { raw::View::new(owner.storage.as_ref(), key.index) };
        if key.index.is_linked(view.hook()) || view.grant_index::<usize>(key.lane.get()).is_none() {
            return handoff::Grant::Pending;
        }
        // SAFETY: this active lease exclusively owns the parked, unlinked grant.
        owner.free.recycle(unsafe { view.detached() });
        self.active = None;
        // SAFETY: the retired registration owned this initialized grant exactly once.
        handoff::Grant::Ready(unsafe { view.take_grant() })
    }
}

const _: () = {
    assert!(mem::size_of::<Bounds<usize>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Error>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Storage<(), num::NonZero<usize>>>() == 24);
    assert!(mem::size_of::<Lanes<()>>() == 5 * mem::size_of::<usize>());
    assert!(mem::size_of::<Option<Lanes<()>>>() == mem::size_of::<Lanes<()>>());
    assert!(mem::size_of::<Lease<'static, usize>>() == 2 * mem::size_of::<usize>());
    assert!(mem::align_of::<Lease<'static, usize>>() == mem::align_of::<usize>());
    assert!(mem::size_of::<Lanes<usize, fifo::Scope<'static>>>() == mem::size_of::<Lanes<usize>>());
    assert!(
        mem::size_of::<Lease<'static, usize, Fixed<2>, usize, usize>>()
            == 2 * mem::size_of::<usize>()
    );
    assert!(
        mem::align_of::<Lease<'static, usize, Fixed<2>, usize, usize>>()
            == mem::align_of::<usize>()
    );
};
