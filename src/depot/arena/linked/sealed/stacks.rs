use std::{mem, num::NonZero};

use crate::{
    alloc::array,
    base::marker::ThreadBound,
    depot::{
        array::Index,
        capacity::{Count, Reason},
        queue::ring,
    },
};

const END: u16 = u16::MAX;

pub struct Record<P, M> {
    pub data: P,
    pub meta: M,
    first: u16,
    second: u16,
}

pub struct Stacks<P, M, C: Copy, S: Copy, const N: usize> {
    rings: [ring::raw::Window<Record<P, M>>; N],
    slabs: Slabs<C, S>,
}

struct Slabs<C, S> {
    first: Slab<C>,
    second: Slab<S>,
}

type Nodes<T, A = ()> = array::raw::Block<mem::MaybeUninit<Node<T>>, u16, A>;

#[repr(C)]
struct Node<T> {
    value: T,
    next: u16,
}

struct State {
    free: u16,
    live: u16,
    limit: u16,
    _thread: ThreadBound,
}

struct Slab<T>(Nodes<T, State>);

struct Growth<'a, T, A = NonZero<u32>> {
    slab: &'a mut Slab<T>,
    spare: A,
}

impl<T: Copy> Slab<T> {
    fn new(limit: u16) -> Self {
        Self(Nodes::empty(State {
            free: END,
            live: 0,
            limit,
            _thread: ThreadBound::NEW,
        }))
    }

    fn available(&self) -> usize {
        let state = self.0.state();
        usize::from(state.limit - state.live)
    }

    fn bytes(&self) -> usize {
        usize::from(*self.0.extent()) * size_of::<Node<T>>()
    }

    fn plan(&mut self, extra: u16, floor: NonZero<u32>) -> Result<Option<Growth<'_, T>>, Reason> {
        let state = self.0.state();
        let need = u32::from(state.live) + u32::from(extra);
        let capacity = *self.0.extent();
        if need <= u32::from(capacity) {
            return Ok(None);
        }
        let spare = Count::geometric(capacity.into(), need as usize, state.limit.into(), floor)
            .ok_or(Reason::Full)?;
        Ok(Some(Growth { slab: self, spare }))
    }

    fn drain(&mut self, head: u16) -> Drain<'_, T> {
        Drain { slab: self, head }
    }
}

impl<'a, T> Growth<'a, T> {
    fn allocate(self) -> Result<Growth<'a, T, Nodes<T>>, Reason> {
        Ok(Growth {
            slab: self.slab,
            spare: Nodes::try_new(self.spare.get() as u16, ()).map_err(Reason::Allocation)?,
        })
    }
}

impl<T> Growth<'_, T, Nodes<T>> {
    fn commit(self) {
        let len = usize::from(*self.slab.0.extent());
        unsafe { self.slab.0.relocate(self.spare, [(0, 0, len)]) };
    }
}

#[must_use]
pub struct Reservation<'a, P, M, C: Copy, S: Copy, const N: usize> {
    store: &'a mut Stacks<P, M, C, S, N>,
    lane: Index<N>,
    demand: [u16; 2],
}

impl<P, M, C: Copy, S: Copy, const N: usize> Stacks<P, M, C, S, N> {
    pub fn new(limits: [Count; N], first: u16, second: u16) -> Self {
        const { assert!(!mem::needs_drop::<Record<P, M>>()) };
        Self {
            rings: limits.map(ring::raw::Window::new),
            slabs: Slabs {
                first: Slab::new(first),
                second: Slab::new(second),
            },
        }
    }

    pub fn rings(&self) -> &[ring::raw::Window<Record<P, M>>; N] {
        &self.rings
    }

    pub fn available(&self) -> (usize, usize) {
        (self.slabs.first.available(), self.slabs.second.available())
    }

    pub fn resident(&self) -> usize {
        let Slabs { first, second } = &self.slabs;
        let mut bytes = first.bytes().saturating_add(second.bytes());
        for ring in &self.rings {
            bytes = bytes.saturating_add(ring.capacity() * size_of::<Record<P, M>>());
        }
        bytes
    }

    pub fn reserve(
        &mut self,
        lane: Index<N>,
        demand: [u16; 2],
        floor: NonZero<u32>,
    ) -> Result<Reservation<'_, P, M, C, S, N>, Reason> {
        let window = lane.get_mut(&mut self.rings);
        if demand == [0, 0] {
            let _ = window.try_grow(floor)?.commit();
        } else {
            let first = self.slabs.first.plan(demand[0], floor)?;
            let second = self.slabs.second.plan(demand[1], floor)?;
            let ring = window.try_grow(floor)?;
            if first.is_some() || second.is_some() {
                let first = first.map(Growth::allocate).transpose()?;
                let second = second.map(Growth::allocate).transpose()?;
                if let Some(first) = first {
                    first.commit();
                }
                if let Some(second) = second {
                    second.commit();
                }
            }
            let _ = ring.commit();
        }
        Ok(Reservation {
            store: self,
            lane,
            demand,
        })
    }

    pub fn scan<const REVERSE: bool>(&mut self, lane: Index<N>) -> Scan<'_, P, M, C, S, REVERSE> {
        Scan {
            sweep: lane.get_mut(&mut self.rings).scan(),
            slabs: &mut self.slabs,
        }
    }
}

impl<'a, P, M, C: Copy, S: Copy, const N: usize> Reservation<'a, P, M, C, S, N> {
    pub fn rings(&self) -> &[ring::raw::Window<Record<P, M>>; N] {
        self.store.rings()
    }

    pub fn insert(self, data: P, meta: M) -> Pending<'a, P, M, C, S> {
        let ring = self.lane.get_mut(&mut self.store.rings);
        let tail = unsafe { ring.vacant() };
        Pending {
            slot: tail.insert(Record {
                data,
                meta,
                first: END,
                second: END,
            }),
            first: self.store.slabs.first.drain(END),
            second: self.store.slabs.second.drain(END),
            left: self.demand,
        }
    }
}

#[must_use]
pub struct Pending<'a, P, M, C: Copy, S: Copy> {
    slot: ring::raw::Pending<'a, Record<P, M>>,
    first: Drain<'a, C>,
    second: Drain<'a, S>,
    left: [u16; 2],
}

impl<P, M, C: Copy, S: Copy> Pending<'_, P, M, C, S> {
    pub fn first(&mut self) -> Push<'_, C> {
        self.first.grant(&mut self.left[0])
    }

    pub fn second(&mut self) -> Push<'_, S> {
        self.second.grant(&mut self.left[1])
    }

    pub fn publish(mut self) {
        let record = self.slot.get_mut();
        record.first = mem::replace(&mut self.first.head, END);
        record.second = mem::replace(&mut self.second.head, END);
        self.slot.publish();
    }
}

pub struct Push<'a, T> {
    slab: &'a mut Slab<T>,
    head: &'a mut u16,
    left: &'a mut u16,
}

impl<T: Copy> Push<'_, T> {
    pub fn push(&mut self, value: T) -> Result<(), T> {
        let Some(left) = self.left.checked_sub(1) else {
            return Err(value);
        };
        let (state, nodes) = self.slab.0.parts_mut();
        let recycled = state.free != END;
        let index = if recycled { state.free } else { state.live };
        let node = unsafe { nodes.get_unchecked_mut(usize::from(index)) };
        if recycled {
            state.free = unsafe { node.assume_init_ref().next };
        }
        node.write(Node {
            value,
            next: *self.head,
        });
        *self.head = index;
        *self.left = left;
        state.live += 1;
        Ok(())
    }
}

pub struct Drain<'a, T: Copy> {
    slab: &'a mut Slab<T>,
    head: u16,
}

impl<T: Copy> Drain<'_, T> {
    fn grant<'a>(&'a mut self, left: &'a mut u16) -> Push<'a, T> {
        Push {
            slab: self.slab,
            head: &mut self.head,
            left,
        }
    }
}

impl<T: Copy> Iterator for Drain<'_, T> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        let index = self.head;
        if index == END {
            return None;
        }
        let (state, nodes) = self.slab.0.parts_mut();
        let node = unsafe {
            nodes
                .get_unchecked_mut(usize::from(index))
                .assume_init_mut()
        };
        self.head = node.next;
        node.next = state.free;
        state.free = index;
        state.live -= 1;
        Some(node.value)
    }
}

impl<T: Copy> Drop for Drain<'_, T> {
    fn drop(&mut self) {
        while self.next().is_some() {}
    }
}

pub struct Scan<'a, P, M, C, S, const REVERSE: bool> {
    sweep: ring::raw::Sweep<'a, Record<P, M>, REVERSE>,
    slabs: &'a mut Slabs<C, S>,
}

pub struct Entry<'s, 'a, P, M, C, S, const REVERSE: bool> {
    item: ring::raw::Item<'s, 'a, Record<P, M>, REVERSE>,
    slabs: &'s mut Slabs<C, S>,
}

impl<'a, P, M, C, S, const REVERSE: bool> Scan<'a, P, M, C, S, REVERSE> {
    pub fn entry(&mut self) -> Option<Entry<'_, 'a, P, M, C, S, REVERSE>> {
        Some(Entry {
            item: self.sweep.entry()?,
            slabs: self.slabs,
        })
    }

    pub fn finish(self) -> usize {
        self.sweep.finish()
    }
}

impl<'s, P, M, C: Copy, S: Copy, const REVERSE: bool> Entry<'s, '_, P, M, C, S, REVERSE> {
    pub fn get_mut(&mut self) -> (&mut P, &mut M) {
        let record = self.item.get_mut();
        (&mut record.data, &mut record.meta)
    }

    pub fn keep(self) {
        self.item.keep();
    }

    pub fn detach(self) -> (&'s Record<P, M>, Drain<'s, C>, Drain<'s, S>) {
        let record = self.item.detach().detach();
        let Slabs { first, second } = self.slabs;
        let first = first.drain(mem::replace(&mut record.first, END));
        let second = second.drain(mem::replace(&mut record.second, END));
        (record, first, second)
    }
}

const _: () = {
    assert!(size_of::<Slab<()>>() == 2 * size_of::<usize>());
    assert!(size_of::<Record<(), ()>>() == 4);
    assert!(size_of::<Drain<'_, ()>>() == 2 * size_of::<usize>());
};
