use crate::{
    alloc::{self, array},
    base::{cell::region, num::bounded},
    depot::{
        self,
        arena::linked::{self, fifo, fifo::ends},
        capacity::Count,
    },
};
use std::{mem, ptr};

mod bound;
mod cursor;
mod index;
mod live;
mod node;
mod reserve;
mod store;
mod vacant;

pub use bound::Bound;
pub use cursor::Cursor;
pub(crate) use cursor::Drain;
pub use index::Index;
pub use live::Live;
use live::Slot;
pub use node::Node;
pub use reserve::Reserve;
pub(in crate::depot) use store::Removed;
pub use store::Store;
pub use vacant::Vacant;

pub struct Seat<'a, T, G> {
    slot: Vacant<T, Borrow<'a, T, false>>,
    held: G,
}

pub struct Placed<'a, T, U, G> {
    seat: Seat<'a, T, G>,
    value: ptr::NonNull<U>,
}

impl<'a, T, G> Seat<'a, T, G> {
    pub fn place<U>(mut self, value: U) -> Placed<'a, T, U, G> {
        const {
            assert!(mem::size_of::<U>() <= mem::size_of::<T>());
            assert!(mem::align_of::<U>() <= mem::align_of::<T>());
        }
        let field = ptr::NonNull::from(self.slot.get_mut()).cast::<U>();
        unsafe { field.write(value) };
        Placed {
            seat: self,
            value: field,
        }
    }

    pub fn into_inner(self) -> G {
        drop(self.slot);
        self.held
    }
}

impl<'a, T, U, G> Placed<'a, T, U, G> {
    pub fn get(&self) -> &U {
        unsafe { self.value.as_ref() }
    }

    pub fn take(self) -> (U, Seat<'a, T, G>) {
        let placed = mem::ManuallyDrop::new(self);
        unsafe { (placed.value.read(), ptr::read(&placed.seat)) }
    }

    pub fn into_parts(self) -> (U, G) {
        let (value, seat) = self.take();
        (value, seat.into_inner())
    }
}

impl<T, U, G> Drop for Placed<'_, T, U, G> {
    fn drop(&mut self) {
        unsafe { self.value.drop_in_place() };
    }
}

pub struct Retained<T, H> {
    value: T,
    held: H,
}

impl<T, H> Retained<T, H> {
    pub fn value(&self) -> &T {
        &self.value
    }

    pub fn into_parts(self) -> (T, H) {
        (self.value, self.held)
    }
}

/// A slot count whose exact allocation layout has been validated.
#[repr(transparent)]
#[derive(Debug)]
pub struct Capacity<T> {
    /// The absent-link sentinel is excluded from every admitted extent.
    plan: array::Plan<Node<T>, Count>,
}

impl<T> Capacity<T> {
    pub fn new(capacity: usize) -> Result<Self, alloc::Overflow> {
        let raw = bounded::raw::U32::<0, { u32::MAX - 1 }>::from_usize(capacity)
            .ok_or(alloc::Overflow)?;
        Ok(Self {
            plan: array::Plan::try_new(Count::new(raw.get()))?,
        })
    }

    pub(crate) const fn get(self) -> u32 {
        self.plan.extent().raw()
    }

    pub(crate) const fn len(self) -> usize {
        self.plan.extent().get()
    }

    pub fn bundle(self) -> alloc::raw::Bundle<alloc::raw::Layout<Node<T>>> {
        alloc::raw::Bundle::from_plan(&self.plan)
    }
}

impl<T> Clone for Capacity<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Capacity<T> {}

const _: () = assert!(mem::size_of::<Capacity<u64>>() == mem::size_of::<u32>());
const _: () = assert!(mem::size_of::<Node<u64>>() == 2 * mem::size_of::<u64>());

/// A store borrow whose accounting is fixed by its exclusive topology owner.
pub struct Borrow<'a, T, const TRACK: bool>(pub(crate) &'a Store<T>);

// SAFETY: topology owners keep this fixed policy from insertion through removal.
impl<T, const TRACK: bool> linked::Sealed<T> for Borrow<'_, T, TRACK> {}

impl<T, const TRACK: bool> linked::Source<T> for Borrow<'_, T, TRACK> {
    const TRACK: bool = TRACK;

    fn store(&self) -> &Store<T> {
        self.0
    }
}

struct Debit<H>(H);

impl<H> Debit<H> {
    unsafe fn place<T, Tag, const BRANCH: u8>(
        self,
        next: Index<Tag>,
        value: impl crate::mem::raw::Convert<T, BRANCH>,
    ) -> (H, Index<Tag>)
    where
        H: linked::Source<T>,
    {
        let (index, slot) = unsafe { self.0.store().claim(Some(next)) };
        unsafe { (*slot).write(crate::mem::raw::Convert::<T, BRANCH>::into(value)) };
        (self.0, index)
    }
}

const _: () = {
    assert!(mem::size_of::<Vacant<u64, &'_ Store<u64>, ()>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Live<u64, &'_ Store<u64>, ()>>() == 2 * mem::size_of::<usize>());
};

type Tag<'id, P> = region::Identity<'id, 0, P>;

#[repr(transparent)]
pub struct Scope<'id, T, P = ()>(depot::raw::Arena<T, Tag<'id, P>>);

#[must_use]
#[repr(transparent)]
pub struct Claim<'a, 'id, T, P = ()>(Vacant<T, &'a Store<T>, Tag<'id, P>>);

impl<'id, T, P> Scope<'id, T, P> {
    pub fn try_new<N>(capacity: usize, _: region::Seed<'id, P, N>) -> Result<Self, alloc::Error> {
        Ok(Self(depot::raw::Arena::try_new(capacity)?))
    }

    pub fn available(&self) -> usize {
        self.0.available()
    }

    pub fn vacant(&self) -> Option<Claim<'_, 'id, T, P>> {
        self.0.vacant().map(Claim)
    }

    pub fn queue<'a>(
        &'a self,
        queue: &'a mut fifo::Fifo<Tag<'id, P>>,
    ) -> Bound<'a, T, Tag<'id, P>> {
        depot::raw::Arena::queue(unsafe { depot::raw::Proof::same(&self.0, queue) })
    }
}

impl<'id, T, P> Claim<'_, 'id, T, P> {
    pub fn publish(self, value: T, queue: &mut fifo::Fifo<Tag<'id, P>>) {
        let node = self.0.insert(value);
        Live::push_back(unsafe { depot::raw::Proof::append(node, queue) });
    }
}

pub struct Partition<'a, T> {
    arena: &'a depot::raw::Arena<T>,
    ends: ends::Exclusive<Index>,
}

#[must_use]
pub struct Append<'a, T> {
    node: Vacant<T, &'a Store<T>>,
    ends: &'a mut ends::Exclusive<Index>,
}

impl<'a, T> Partition<'a, T> {
    pub const fn new(arena: &'a depot::raw::Arena<T>) -> Self {
        Self {
            arena,
            ends: ends::Exclusive::empty(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    pub fn iter(&self) -> linked::Iter<'_, T> {
        depot::raw::Arena::fifo_iter(unsafe { depot::raw::Proof::same(self.arena, &self.ends) })
    }

    pub fn vacant(&mut self) -> Option<Append<'_, T>> {
        Some(Append {
            node: self.arena.vacant()?,
            ends: &mut self.ends,
        })
    }

    pub fn pop_front(&mut self) -> Option<T> {
        let front = depot::raw::Arena::fifo_front(unsafe {
            depot::raw::Proof::same(self.arena, &mut self.ends)
        })?;
        Some(front.pop())
    }
}

impl<T> Append<'_, T> {
    pub fn append(self, value: T) {
        let node = self.node.insert(value);
        Live::append_ends(unsafe { depot::raw::Proof::append(node, self.ends) });
    }
}

impl<T> Drop for Partition<'_, T> {
    fn drop(&mut self) {
        while self.pop_front().is_some() {}
    }
}

const _: () = {
    assert!(mem::size_of::<Scope<'static, u64>>() == 3 * mem::size_of::<usize>());
    assert!(mem::size_of::<Claim<'static, 'static, u64>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Partition<'static, u64>>() == 2 * mem::size_of::<usize>());
};
