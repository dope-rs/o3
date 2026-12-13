use std::{cell, marker, mem, num::NonZero, ptr::NonNull};

use crate::depot::arena::linked::{
    self,
    fifo::{self, ends},
};
use crate::depot::queue::pool::fair::{Gate, Lanes, Slot, State};
use crate::{
    alloc,
    base::cell::region,
    depot::{self, capacity, queue::pool},
    mem::credit::fair,
};

mod sealed;

pub struct Table<'d, T, S> {
    block: depot::raw::QueueBlock<(T, NonZero<u32>), Lane<S>, NonZero<u32>, true>,
    chains: [ends::Cell<Link<S>>; 2],
    scan: cell::Cell<Option<NonZero<u32>>>,
    domain: marker::PhantomData<*mut &'d Gate<'d>>,
}

pub struct Member<'a, 'd, T, S> {
    owner: &'a Table<'d, T, S>,
    lane: &'a Lane<S>,
}

pub struct Cursor<'a> {
    scan: &'a cell::Cell<Option<NonZero<u32>>>,
    position: NonZero<u32>,
    extent: NonZero<u32>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Error {
    Count(usize),
    Weight(u64),
    Full,
}

type Link<S> = Option<NonNull<Lane<S>>>;
type Weight = NonZero<u32>;
type Head<'a, 'd, T, S> = (Member<'a, 'd, T, S>, ends::Front<'a, Link<S>>);

struct Lane<S> {
    state: S,
    queue: cell::UnsafeCell<fifo::Fifo>,
    weight: cell::Cell<u32>,
    next: [cell::Cell<Link<S>>; 2],
}

impl<S: Default> pool::Init<NonZero<u32>> for Lane<S> {
    fn init(_: capacity::Count) -> Self {
        Self {
            state: S::default(),
            queue: cell::UnsafeCell::new(fifo::Fifo::new()),
            weight: cell::Cell::new(0),
            next: [const { cell::Cell::new(None) }; 2],
        }
    }
}

fn try_charge<E>(held: u32, shared: &cell::Cell<u32>, full: E) -> Result<(), E> {
    if held != 0 {
        shared.set(shared.get().checked_sub(1).ok_or(full)?);
    }
    Ok(())
}

fn refund(left: u32, shared: &cell::Cell<u32>) {
    if left != 0 {
        shared.set(shared.get() + 1);
    }
}

impl<'d, T, S> Table<'d, T, S> {
    pub fn try_new(plan: pool::Plan<NonZero<u32>>, _: &Gate<'d>) -> Result<Self, alloc::Error>
    where
        S: Default,
    {
        Ok(Self {
            block: plan.try_block()?,
            chains: [const { ends::Cell::empty() }; 2],
            scan: cell::Cell::new(None),
            domain: marker::PhantomData,
        })
    }

    pub fn get(&self, index: usize) -> Option<Member<'_, 'd, T, S>> {
        Some(Member {
            owner: self,
            lane: self.block.slots().get(index)?,
        })
    }

    pub fn is_pending(&self) -> bool {
        !self.chains[0].is_empty() || !self.chains[1].is_empty() || self.scan.get().is_some()
    }

    pub fn start_scan(&self) {
        self.scan.set(Some(NonZero::<u32>::MIN));
    }

    pub fn current(&self) -> Option<(Member<'_, 'd, T, S>, Cursor<'_>)> {
        let position = self.scan.get()?;
        let member = Member {
            owner: self,
            lane: unsafe {
                self.block
                    .slots()
                    .get_unchecked((position.get() - 1) as usize)
            },
        };
        let cursor = Cursor {
            scan: &self.scan,
            position,
            extent: self.block.count(),
        };
        Some((member, cursor))
    }

    fn front<const SECOND: bool>(&self) -> Option<Head<'_, 'd, T, S>> {
        let head = self.chains[SECOND as usize].front()?;
        let member = Member {
            owner: self,
            lane: unsafe { head.get().as_ref() },
        };
        Some((member, head))
    }

    pub fn take_front<const SECOND: bool>(&self) -> Option<&S> {
        let (member, head) = self.front::<SECOND>()?;
        member.unlink::<SECOND>(head);
        Some(member.state())
    }

    pub fn drain_one<const SECOND: bool>(
        &self,
        token: &mut Gate<'d>,
    ) -> Option<(Member<'_, 'd, T, S>, bool)> {
        let (member, head) = self.front::<SECOND>()?;
        let (item, empty) = member.pop(token);
        if empty {
            member.unlink::<SECOND>(head);
        }
        drop(item);
        Some((member, empty))
    }
}

impl Cursor<'_> {
    pub fn advance(self) {
        self.scan.set(if self.position == self.extent {
            None
        } else {
            self.position.checked_add(1)
        });
    }
}

impl<'a, 'd, T, S> Member<'a, 'd, T, S> {
    pub const fn state(&self) -> &'a S {
        &self.lane.state
    }

    pub fn is_empty(&self) -> bool {
        self.lane.weight.get() == 0
    }

    pub fn is_linked<const SECOND: bool>(&self) -> bool {
        self.lane.next[SECOND as usize].get().is_some()
    }

    pub fn enqueue<const SECOND: bool>(&self) {
        let link = &self.lane.next[SECOND as usize];
        if link.get().is_some() {
            return;
        }
        let queue = &self.owner.chains[SECOND as usize];
        let previous = queue.back();
        let this = NonNull::from(self.lane);
        link.set(Some(this));
        unsafe {
            if let Some(tail) = previous {
                tail.as_ref().next[SECOND as usize].set(Some(this));
            }
            ends::Cell::push_back(depot::raw::Proof::insert(queue, this, previous));
        }
    }

    fn unlink<const SECOND: bool>(&self, head: ends::Front<'_, Link<S>>) {
        let link = self.lane.next[SECOND as usize].take();
        let next = if link == Some(head.get()) { None } else { link };
        let _ = ends::Front::advance(unsafe { depot::raw::Proof::detach(head, next) });
    }

    fn queue<'t>(&'t self, _: &'t mut Gate<'d>) -> &'t mut fifo::Fifo {
        unsafe { &mut *self.lane.queue.get() }
    }

    pub fn try_push(
        &self,
        token: &mut Gate<'d>,
        value: T,
        weight: Weight,
        count: NonZero<u32>,
        limit: Weight,
    ) -> Result<(), (T, Error)> {
        let queue = self.queue(token);
        let len = queue.len();
        if len >= count.get() as usize {
            return Err((value, Error::Count(len + 1)));
        }
        let held = self.lane.weight.get();
        let total = u64::from(held) + u64::from(weight.get());
        if total > u64::from(limit.get()) {
            return Err((value, Error::Weight(total)));
        }
        let store = self.owner.block.store();
        if let Err(error) = try_charge(held, &store.available, Error::Full) {
            return Err((value, error));
        }
        self.lane.weight.set(total as u32);
        unsafe {
            let bound = linked::raw::Bound::<_, _, false>::new(queue, store);
            linked::raw::Vacant::reserve(bound).append((value, weight));
        }
        Ok(())
    }

    pub fn pop(&self, token: &mut Gate<'d>) -> (Option<T>, bool) {
        let store = self.owner.block.store();
        let mut bound = unsafe { linked::raw::Bound::<_, _, false>::new(self.queue(token), store) };
        let Some((value, weight)) = bound.pop_front() else {
            return (None, true);
        };
        let left = self.lane.weight.get().wrapping_sub(weight.get());
        self.lane.weight.set(left);
        refund(left, &store.available);
        (Some(value), left == 0)
    }
}

/// One fair lane retaining its exact owner and exclusive region brand.
pub struct Binding<'a, 'd, T, S = ()> {
    pub(super) owner: &'a Lanes<'d, T, S>,
    pub(super) slot: &'a Slot<S>,
}

/// The original lane loan retaining one initialized head through admission.
pub struct Front<'loan, 'source: 'loan, 'd, T, S = ()> {
    binding: Binding<'source, 'd, T, S>,
    index: linked::raw::Index,
    loan: marker::PhantomData<&'loan mut Gate<'d>>,
}

impl<T, S> Copy for Binding<'_, '_, T, S> {}

impl<T, S> Clone for Binding<'_, '_, T, S> {
    fn clone(&self) -> Self {
        *self
    }
}

/// One unused queue slot entitlement bound to its original fair lane.
#[must_use = "a fair queue reservation must be published or returned"]
pub struct Permit<'a, 'd, T, S = ()> {
    binding: Binding<'a, 'd, T, S>,
}

impl<'a, 'd, T, S> Binding<'a, 'd, T, S> {
    /// Projects an admitted lane while retaining its exact owner and region.
    pub fn from_source(
        source: depot::raw::Proof<(&'a Lanes<'d, T, S>, usize), capacity::Physical>,
    ) -> Self {
        sealed::resolve(source)
    }

    pub const fn index(self) -> usize {
        sealed::index(self).get()
    }

    pub fn view<'t>(self, token: &'t Gate<'d>) -> pool::View<'t, T, State<S>, false>
    where
        'a: 't,
    {
        pool::View::new(self.owner.inner.store(), sealed::slot(self, token))
    }

    /// The original slot capacity excludes u32::MAX and bounds the held count.
    pub fn reserve(self) -> Result<Permit<'a, 'd, T, S>, fair::Cause<usize>> {
        let held = sealed::held(self);
        let count = held.get().raw();
        let [axis] = fair::Axis::ALL;
        let full = fair::Cause::Exhausted {
            axis,
            required: 1,
            available: 0,
        };
        try_charge(count, &self.owner.inner.store().available, full)?;
        held.set(capacity::Count::new(count + 1));
        Ok(Permit { binding: self })
    }

    pub fn take_front(self, token: &mut Gate<'d>) -> Option<(T, Permit<'a, 'd, T, S>)> {
        self.front_entry(token).map(Front::take)
    }

    /// Retains this exact head until consumed; dropping it leaves the lane unchanged.
    pub fn front_entry<'t>(self, token: &'t mut Gate<'d>) -> Option<Front<'t, 'a, 'd, T, S>>
    where
        'a: 't,
    {
        Some(self.split_front(token)?.0)
    }

    pub fn split_front<'t>(
        self,
        token: &'t mut Gate<'d>,
    ) -> Option<(
        Front<'t, 'a, 'd, T, S>,
        &'t mut region::Cells<region::Identity<'d>>,
    )>
    where
        'a: 't,
    {
        let front = Front {
            binding: self,
            index: sealed::first(self, token)?,
            loan: marker::PhantomData,
        };
        Some((front, region::Cells::from_token(token)))
    }

    /// # Safety
    /// Matching region authority keeps this queue and its values exclusive until the front ends.
    /// Other token uses cannot access them or invalidate the head or allocation; only the disjoint held count and immutable index remain accessible.
    pub unsafe fn front_mut(self, token: &mut Gate<'d>) -> Option<Front<'a, 'a, 'd, T, S>> {
        let Front { binding, index, .. } = self.front_entry(token)?;
        Some(Front {
            binding,
            index,
            loan: marker::PhantomData,
        })
    }
}

impl<'source, 'd, T, S> Front<'_, 'source, 'd, T, S> {
    pub fn get(&self) -> &T {
        sealed::value(self)
    }

    pub fn take(self) -> (T, Permit<'source, 'd, T, S>) {
        let binding = self.binding;
        (sealed::head(self).pop(), Permit { binding })
    }

    /// Moves the value to its final place before returning the original slot.
    pub fn take_into<U, const BRANCH: u8>(
        self,
        place: &mut mem::MaybeUninit<U>,
    ) -> Permit<'source, 'd, T, S>
    where
        T: crate::mem::raw::Convert<U, BRANCH>,
    {
        let binding = self.binding;
        sealed::head(self).move_into(place);
        Permit { binding }
    }
}

impl<'d, T, S> Permit<'_, 'd, T, S> {
    pub fn state_mut<'b>(&'b self, token: &'b mut Gate<'d>) -> &'b mut S {
        sealed::state(self, token)
    }

    pub fn insert<const FRONT: bool, const BRANCH: u8>(
        self,
        token: &mut Gate<'d>,
        value: impl crate::mem::raw::Convert<T, BRANCH>,
    ) {
        sealed::claim::<_, _, BRANCH>(self, token, value).publish::<FRONT>();
    }
}

impl<T, S> Drop for Permit<'_, '_, T, S> {
    fn drop(&mut self) {
        let held = sealed::held(self.binding);
        let left = held.get().raw() - 1;
        held.set(capacity::Count::new(left));
        refund(left, &self.binding.owner.inner.store().available);
    }
}

const _: () = {
    const WORD: usize = mem::size_of::<usize>();
    assert!(mem::size_of::<Lane<()>>() == 4 * mem::size_of::<u32>() + 2 * WORD);
    assert!(mem::align_of::<Lane<()>>() == mem::align_of::<usize>());

    let _: [(); 2 * WORD] = [(); mem::size_of::<State<u64>>()];
    let _: [(); 2 * WORD] = [(); mem::size_of::<Binding<'_, '_, u64>>()];
    let _: [(); 2 * WORD] = [(); mem::size_of::<Permit<'_, '_, u64>>()];
    let _: [(); 2 * WORD] = [(); mem::size_of::<Option<Permit<'_, '_, u64>>>()];
};
