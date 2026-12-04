//! Fixed-domain resident values scheduled through an insertion-ordered round-robin
//! lane ring.

use std::{cell, convert::Infallible, marker, mem, num, ptr};

use crate::{
    alloc,
    depot::{
        self, capacity,
        queue::{links, round},
    },
};
pub(super) use grant::Grant;
pub use lanes::Lanes;

pub mod fifo;
mod grant;
pub mod handoff;
mod lanes;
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

type Storage<T, L> = alloc::raw::Block<Capacity<T, L>, (), (), depot::raw::Node<T>>;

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

impl<'a, T> Lane<'a, T> {
    fn new(owner: &'a T, index: links::Index) -> Self {
        Self { owner, index }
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

    fn take_active<const ROTATE: bool>(owner: &'a Lanes<W, L, G, P>) -> Option<W> {
        let lane = Self::new(owner, owner.round.first()?);
        // SAFETY: the active front retains its reciprocal, nonempty resident FIFO.
        let vacant = round::Join::active::<ROTATE>(unsafe { depot::raw::Proof::new(lane.join()) });
        // SAFETY: this detached front belongs to the active lane and owns an initialized wake.
        Some(unsafe { lane.finish::<false>(vacant).take() })
    }

    fn finish<const PARK: bool>(self, vacant: links::Detached<'a>) -> &'a raw::Entry<W, G> {
        // SAFETY: removal from this lane detached a resident in its original store.
        let entry = unsafe { raw::View::new(self.owner.storage.as_ref(), vacant.index()) };
        if PARK {
            vacant.park();
        } else {
            vacant.idle();
        }
        entry.into_ref()
    }

    fn pop<const PARK: bool>(self) -> Option<&'a raw::Entry<W, G>> {
        // SAFETY: the admitted lane retains its reciprocal FIFO and exact active ring.
        let vacant = round::Join::pop(unsafe { depot::raw::Proof::new(self.join()) })?;
        Some(self.finish::<PARK>(vacant))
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
            Some(binding) => {
                let view = binding.view();
                let same = ptr::eq(binding.owner, self.owner);
                let linked = same && binding.index.is_linked(view.hook());
                if !linked && let Some(index) = view.grant_index(index) {
                    return Err(Reject::GrantPending { index });
                }
                if !same {
                    return Err(Reject::Active { index });
                }
                if !linked || binding.lane != self.index {
                    let vacant = if linked {
                        // SAFETY: this lease still belongs to its previous lane.
                        unsafe { binding.unlink() }
                    } else {
                        // SAFETY: the existing lease owns this detached, ungranted hook.
                        unsafe { view.detached() }
                    };
                    self.push(vacant);
                    binding.lane = self.index;
                }
                view
            }
            None => {
                // SAFETY: the free list and nodes share this owner's immutable extent.
                let view =
                    unsafe { raw::View::acquire(&self.owner.free, self.owner.storage.as_ref()) }
                        .ok_or(Reject::Full { index })?;
                // SAFETY: acquisition transferred this hook out of the free list.
                self.push(unsafe { view.detached() });
                slot.active = Some(Binding {
                    owner: self.owner,
                    index: *view.key(),
                    lane: self.index,
                });
                view
            }
        };
        view.initialize(value);
        Ok(())
    }

    fn push(self, vacant: links::Detached<'a>) {
        // SAFETY: the source belongs to the same owner as this retained lane.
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

struct Binding<'a, T> {
    owner: &'a T,
    index: links::Index,
    lane: links::Index,
}

impl<'a, W, L, G, P: Grant> Binding<'a, Lanes<W, L, G, P>> {
    fn view(&self) -> raw::View<'a, raw::Entry<W, G>> {
        // SAFETY: the active binding retains its exact owner's resident entry.
        unsafe { raw::View::new(self.owner.storage.as_ref(), self.index) }
    }

    fn lane(&self) -> Lane<'a, Lanes<W, L, G, P>> {
        Lane::new(self.owner, self.lane)
    }

    /// # Safety
    /// This binding is currently linked in its recorded lane.
    unsafe fn unlink(&self) -> links::Detached<'a> {
        round::Join::remove(unsafe { depot::raw::Proof::new((self.lane().join(), self.index)) })
    }

    fn remove(&self) -> handoff::Cancel<&'a raw::Entry<W, G>> {
        let view = self.view();
        let (vacant, result) = if self.index.is_linked(view.hook()) {
            // SAFETY: the live link retains this exact binding's current lane membership.
            (unsafe { self.unlink() }, handoff::Cancel::Wake)
        } else {
            let result = if view.grant_index::<P>(self.lane.get()).is_some() {
                handoff::Cancel::Grant(&**view.into_ref())
            } else {
                handoff::Cancel::Empty
            };
            // SAFETY: the unlinked binding owns this hook outside the FIFO and free list.
            (unsafe { view.detached() }, result)
        };
        self.owner.free.recycle(vacant);
        result
    }
}

/// Two-word ownership of one slot in an exactly borrowed target.
/// The invariant reference retains the original registration lifetime and !Sync.
#[repr(transparent)]
pub struct Lease<'a, W, L = num::NonZero<usize>, G = Infallible, P: Grant = Infallible> {
    active: Option<Binding<'a, Lanes<W, L, G, P>>>,
    target: marker::PhantomData<cell::Cell<Binding<'a, Lanes<W, L, G, P>>>>,
}

impl<'a, W, L, G, P: Grant> Lease<'a, W, L, G, P> {
    pub const fn new() -> Self {
        Self {
            active: None,
            target: marker::PhantomData,
        }
    }
}

impl<W, L, G, P: Grant> Default for Lease<'_, W, L, G, P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<W, L, G, P: Grant> Drop for Lease<'_, W, L, G, P> {
    fn drop(&mut self) {
        if let Some(binding) = &self.active
            && let handoff::Cancel::Grant(entry) = binding.remove()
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
        let binding = self.active.take()?;
        if matches!(binding.remove(), handoff::Cancel::Empty) && !binding.owner.is_draining() {
            return binding.lane().take_one();
        }
        None
    }
}

impl<W, L, G> Lease<'_, W, L, G, usize> {
    /// Cancels this registration and returns any delivered grant.
    pub fn cancel(&mut self) -> handoff::Cancel<G> {
        let Some(binding) = self.active.take() else {
            return handoff::Cancel::Empty;
        };
        match binding.remove() {
            handoff::Cancel::Wake => handoff::Cancel::Wake,
            // SAFETY: removing the parked registration returned its initialized grant.
            handoff::Cancel::Grant(entry) => handoff::Cancel::Grant(unsafe { entry.take_grant() }),
            handoff::Cancel::Empty => handoff::Cancel::Empty,
        }
    }

    pub fn take_grant(&mut self) -> handoff::Grant<G> {
        let Some(binding) = &self.active else {
            return handoff::Grant::Empty;
        };
        let view = binding.view();
        if binding.index.is_linked(view.hook())
            || view.grant_index::<usize>(binding.lane.get()).is_none()
        {
            return handoff::Grant::Pending;
        }
        // SAFETY: this active lease exclusively owns the parked, unlinked grant.
        binding.owner.free.recycle(unsafe { view.detached() });
        self.active = None;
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
