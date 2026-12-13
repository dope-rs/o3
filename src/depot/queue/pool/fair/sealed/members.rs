use std::{cell, marker, mem, num::NonZero, ptr::NonNull};

use crate::{
    alloc,
    depot::{
        self,
        arena::linked::{
            self,
            fifo::{self, ends},
        },
        queue::pool::{
            self,
            fair::{
                Gate,
                sealed::{refund, try_charge},
            },
        },
    },
};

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
pub enum PushError {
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

impl<S: Default> pool::Init for Lane<S> {
    fn init() -> Self {
        Self {
            state: S::default(),
            queue: cell::UnsafeCell::new(fifo::Fifo::new()),
            weight: cell::Cell::new(0),
            next: [const { cell::Cell::new(None) }; 2],
        }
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
    ) -> Result<(), (T, PushError)> {
        let queue = self.queue(token);
        let len = queue.len();
        if len >= count.get() as usize {
            return Err((value, PushError::Count(len + 1)));
        }
        let held = self.lane.weight.get();
        let total = u64::from(held) + u64::from(weight.get());
        if total > u64::from(limit.get()) {
            return Err((value, PushError::Weight(total)));
        }
        let store = self.owner.block.store();
        if let Err(error) = try_charge(held, &store.available, PushError::Full) {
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

const _: () = {
    const WORD: usize = mem::size_of::<usize>();
    assert!(mem::size_of::<Lane<()>>() == 4 * mem::size_of::<u32>() + 2 * WORD);
    assert!(mem::align_of::<Lane<()>>() == mem::align_of::<usize>());
};
