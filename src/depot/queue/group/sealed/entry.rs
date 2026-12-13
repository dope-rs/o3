use std::{iter, mem, num::NonZero, ops, ptr};

use crate::{
    alloc::array,
    depot::{
        self,
        array::Index,
        capacity,
        queue::{
            group::{self, Row, sealed::trees},
            indexed::slab::{self, phase},
            links,
        },
    },
    mem::{credit, slot},
};

pub struct Batch<'a, V, const LANES: usize, const K: usize, const R: usize = 0> {
    ledger: &'a mut group::Ledger<V, LANES>,
}

impl<'a, V, const LANES: usize, const K: usize, const R: usize> Batch<'a, V, LANES, K, R> {
    pub fn new(ledger: &'a mut group::Ledger<V, LANES>) -> Result<Self, group::Error<LANES>> {
        let free = ledger.available();
        if let Some(count) = NonZero::new(const { capacity::run_slots::<K, R>() })
            && count.get() > free
        {
            return Err(group::Error::Entries(credit::Error::new(count, free)));
        }
        Ok(Self { ledger })
    }

    pub fn bind(
        self,
        owners: [(Index<LANES>, u64); K],
    ) -> Result<Entry<'a, V, LANES, K, R>, group::Error<LANES>> {
        self.bind_in(slot::Vacant::new(&mut mem::MaybeUninit::uninit()), owners)
            .map(slot::Occupied::into_inner)
    }

    pub fn bind_in<'s, B>(
        self,
        mut out: slot::Vacant<'s, Entry<'a, V, LANES, K, R>, B>,
        owners: [(Index<LANES>, u64); K],
    ) -> Result<slot::Occupied<'s, Entry<'a, V, LANES, K, R>, B>, group::Error<LANES>> {
        let ledger = self.ledger;
        let place = out.as_mut_ptr();
        let storage = unsafe { &mut *ptr::addr_of_mut!((*place).bindings).cast() };
        let bindings = slot::Vacant::<[trees::Binding; K]>::new(storage);
        let bound = match array::raw::Fill::new(bindings).next() {
            ops::ControlFlow::Break(full) => full,
            ops::ControlFlow::Continue(mut slot) => {
                let &(lane, mut previous) = slot.get(&owners);
                let (mut root, mut binding) = ledger
                    .map
                    .intern(previous)
                    .map_err(|cause| group::Error::owner(lane, previous, cause, &ledger.entries))?;
                loop {
                    let owner = trees::Node::new(binding.node());
                    slot = match slot.insert(binding).next() {
                        ops::ControlFlow::Break(full) => break full,
                        ops::ControlFlow::Continue(slot) => slot,
                    };
                    let &(lane, key) = slot.get(&owners);
                    if key == previous {
                        binding = trees::Binding::existing(&owner);
                        continue;
                    }
                    binding = match root.intern(key) {
                        Ok(binding) => binding,
                        Err(cause) => {
                            ledger.map.cancel(slot.as_slice());
                            return Err(group::Error::owner(lane, key, cause, &ledger.entries));
                        }
                    };
                    previous = key;
                }
            }
        };
        mem::forget(bound);
        unsafe {
            ledger.entries.block.claim::<K, R>(
                &mut *ptr::addr_of_mut!((*place).heads).cast(),
                &mut *ptr::addr_of_mut!((*place).tails).cast(),
            );
            ptr::addr_of_mut!((*place).lanes).write(owners.map(|owner| owner.0));
            ptr::addr_of_mut!((*place).ledger).write(ledger);
            Ok(slot::raw::Guard::assume_init(out))
        }
    }
}

pub struct Entry<'a, V, const LANES: usize, const K: usize = 1, const R: usize = 0> {
    pub(super) ledger: &'a mut group::Ledger<V, LANES>,
    pub(super) heads: [links::Index; K],
    pub(super) tails: [[links::Index; R]; K],
    lanes: [Index<LANES>; K],
    pub(super) bindings: [trees::Binding; K],
}

impl<V, const LANES: usize, const K: usize, const R: usize> Drop for Entry<'_, V, LANES, K, R> {
    fn drop(&mut self) {
        for ((head, tail), &lane) in self.heads.iter().zip(&self.tails).zip(&self.lanes) {
            for &index in iter::once(head).chain(tail) {
                drop(group::Vacant {
                    core: &mut self.ledger.entries,
                    index,
                    phase: phase::Target(lane),
                });
            }
        }
        self.ledger.map.cancel(&self.bindings);
    }
}

impl<V, const LANES: usize, const K: usize, const R: usize> Entry<'_, V, LANES, K, R> {
    pub fn insert(self, heads: [V; K], tails: [[V; R]; K]) {
        let rows = self.heads.iter().zip(&self.tails);
        let owners = self.lanes.iter().zip(&self.bindings);
        let inputs = heads.into_iter().zip(tails);
        for (((&head, tail), (&lane, binding)), (first, rest)) in rows.zip(owners).zip(inputs) {
            let entries = &mut self.ledger.entries;
            let mut index = head;
            let mut value = first;
            for (&next, after) in tail.iter().zip(rest) {
                let links = group::Links {
                    owner: trees::Node::new(binding.owner.index()),
                    next: Some(trees::Node::new(next)),
                };
                seat(entries, index).write((value, links));
                index = next;
                value = after;
            }
            let links = group::Links {
                owner: trees::Node::new(binding.owner.index()),
                next: None,
            };
            seat(entries, index).write((value, links));
            tie(self.ledger, lane, head, tail, binding);
        }
        mem::forget(self);
    }

    pub(super) fn link(&mut self) {
        let rows = self.heads.iter().zip(&self.tails);
        let owners = self.lanes.iter().zip(&self.bindings);
        for ((&head, tail), (&lane, binding)) in rows.zip(owners) {
            tie(self.ledger, lane, head, tail, binding);
        }
    }
}

fn tie<V, const LANES: usize, const R: usize>(
    ledger: &mut group::Ledger<V, LANES>,
    lane: Index<LANES>,
    head: links::Index,
    tail: &[links::Index; R],
    binding: &trees::Binding,
) {
    let last = unsafe { slab::Vacant::publish::<false>(&mut ledger.entries, lane, head, tail) };
    let entry = ledger.map.get_mut(&binding.owner);
    let first = Some(trees::Node::new(head));
    match lane
        .get_mut(&mut entry.tails)
        .replace(trees::Node::new(last))
    {
        Some(previous) => {
            let pair = (&mut ledger.entries, previous.index());
            let live = unsafe { Row::initialized(pair) };
            depot::raw::Project::project(live).as_mut().1.next = first;
        }
        None => *lane.get_mut(&mut entry.heads) = first,
    }
    *lane.get_mut(&mut ledger.map.lengths) += 1 + R as u32;
}

pub(super) fn seat<V, const LANES: usize>(
    entries: &mut group::Entries<V, LANES>,
    index: links::Index,
) -> &mut mem::MaybeUninit<group::Stored<V>> {
    unsafe { &mut *entries.block.value(index).cast() }
}
