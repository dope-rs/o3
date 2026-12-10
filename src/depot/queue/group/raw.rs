use std::{array, mem, ops, ptr};

use crate::depot::{
    array::{Index, init},
    queue::{
        group::{self, sealed::trees},
        indexed::slab::{self, phase},
        links,
    },
};

use crate::mem::slot;

/// Holds the exact slots and owner bindings until publication or cancellation.
pub struct Entry<'a, V, const LANES: usize, const N: usize = 1, const K: usize = N> {
    ledger: &'a mut group::Ledger<V, LANES>,
    indices: [links::Index; N],
    lanes: [Index<LANES>; K],
    bindings: [trees::Binding; K],
}

impl<V, const LANES: usize, const N: usize, const K: usize> Drop for Entry<'_, V, LANES, N, K> {
    fn drop(&mut self) {
        for (position, &index) in self.indices.iter().enumerate() {
            drop(group::Vacant {
                core: &mut self.ledger.entries,
                index,
                phase: phase::Target(self.lanes[if K == 1 { 0 } else { position }]),
            });
        }
        self.ledger.map.cancel(&self.bindings);
    }
}

impl<'a, V, const LANES: usize, const N: usize, const K: usize> Entry<'a, V, LANES, N, K> {
    pub(super) fn bind<'s>(
        mut out: slot::raw::Vacant<'s, Self>,
        ledger: &'a mut group::Ledger<V, LANES>,
        owners: [(Index<LANES>, u64); K],
    ) -> Result<slot::Occupied<'s, Self>, group::Error<LANES>> {
        const { assert!(K == N || K == 1 && N != 0) };
        let place = out.get_mut().as_mut_ptr();
        // SAFETY: the bindings plane is disjoint vacant storage for exactly K values.
        let storage = unsafe { &mut *ptr::addr_of_mut!((*place).bindings).cast() };
        let bound = match init::Guard::<trees::Binding, K>::new(storage).next() {
            ops::ControlFlow::Break(full) => full,
            ops::ControlFlow::Continue(slot) => {
                let &(lane, key) = slot.get(&owners);
                let (mut root, first) = ledger
                    .map
                    .intern(key)
                    .map_err(|cause| group::Error::owner(lane, key, cause))?;
                let mut bindings = slot.insert(first);
                loop {
                    let slot = match bindings.next() {
                        ops::ControlFlow::Break(full) => break full,
                        ops::ControlFlow::Continue(slot) => slot,
                    };
                    let &(lane, key) = slot.get(&owners);
                    let prior = slot
                        .zip(&owners)
                        .find_map(|(prior, input)| (input.1 == key).then_some(prior));
                    let binding = match prior {
                        Some(prior) => trees::Binding::existing(&prior.owner),
                        None => match root.intern(key) {
                            Ok(binding) => binding,
                            Err(cause) => {
                                ledger.map.cancel(slot.as_slice());
                                return Err(group::Error::owner(lane, key, cause));
                            }
                        },
                    };
                    bindings = slot.insert(binding);
                }
            }
        };
        mem::forget(bound);
        // SAFETY: Batch admitted N vacancies and every binding is now initialized.
        unsafe {
            ptr::addr_of_mut!((*place).indices).write(ledger.entries.block.claim());
            ptr::addr_of_mut!((*place).lanes).write(owners.map(|owner| owner.0));
            ptr::addr_of_mut!((*place).ledger).write(ledger);
            Ok(out.assume_init())
        }
    }

    /// # Safety
    /// index is below N. The pointer is used only while this reservation is retained;
    /// each written value remains the caller's responsibility until assume_init.
    pub unsafe fn value_ptr(&mut self, index: usize) -> ptr::NonNull<V> {
        let index = unsafe { self.indices.get_unchecked(index) };
        // SAFETY: the retained exact index denotes this reservation's allocated slot.
        unsafe {
            self.ledger
                .entries
                .block
                .values()
                .add(index.get())
                .cast::<group::Entry<V>>()
                .byte_add(mem::offset_of!(group::Entry<V>, value))
                .cast()
        }
    }

    pub fn insert(mut self, values: [V; N]) {
        for (index, value) in values.into_iter().enumerate() {
            // SAFETY: each reserved slot is visited once.
            unsafe { self.value_ptr(index).write(value) };
        }
        // SAFETY: every value was initialized and all loans ended.
        unsafe { self.assume_init() };
    }

    /// # Safety
    /// Every reserved value is initialized once and all value loans have ended.
    pub unsafe fn publish_in(owner: slot::Occupied<'_, Self>) {
        unsafe { owner.detach().publish() };
    }

    /// # Safety
    /// Every reserved V was initialized exactly once and all value loans have ended.
    pub unsafe fn assume_init(self) {
        unsafe { mem::ManuallyDrop::new(self).publish() };
    }

    /// # Safety
    /// Every value is initialized and the reservation destructor is disarmed.
    unsafe fn publish(&mut self) {
        let Self {
            ledger,
            indices,
            lanes,
            bindings,
        } = self;
        for (at, (&lane, binding)) in lanes.iter().zip(bindings.iter()).enumerate() {
            // SAFETY: a binding names this nonempty run and all its live values.
            unsafe {
                if K == 1 {
                    publish_run(ledger, indices, lane, &binding.owner);
                } else {
                    publish_run(ledger, array::from_ref(&indices[at]), lane, &binding.owner);
                }
            }
        }
    }
}

/// # Safety
/// The run is nonempty and owns initialized values in this ledger's reserved slots.
unsafe fn publish_run<V, const LANES: usize, const N: usize>(
    ledger: &mut group::Ledger<V, LANES>,
    run: &[links::Index; N],
    lane: Index<LANES>,
    owner: &trees::Node<trees::Tag>,
) {
    for (at, &index) in run.iter().enumerate() {
        // SAFETY: V is initialized; these disjoint fields complete its exact record.
        unsafe {
            let value = ledger.entries.block.value(index).cast::<group::Entry<V>>();
            ptr::addr_of_mut!((*value).owner).write(trees::Node::new(owner.index()));
            ptr::addr_of_mut!((*value).owner_next)
                .write(run.get(at + 1).copied().map(trees::Node::new));
        }
    }
    let Some((&first, rest)) = run.split_first() else {
        unreachable!("empty");
    };
    // SAFETY: every exact reservation in this run is now fully initialized.
    let last = unsafe {
        slab::raw::publish::<false, _, _, _, _, _>(&mut ledger.entries, lane, first, rest)
    };
    let entry = ledger.map.get_mut(owner);
    let head = Some(trees::Node::new(first));
    match lane
        .get_mut(&mut entry.tails)
        .replace(trees::Node::new(last))
    {
        Some(previous) => {
            previous.bind(&mut ledger.entries).as_mut().owner_next = head;
        }
        None => *lane.get_mut(&mut entry.heads) = head,
    }
    *lane.get_mut(&mut ledger.lane_lengths) += N as u32;
}

pub(super) fn take<V, const LANES: usize>(
    slot: group::Record<'_, V, LANES>,
) -> slot::Occupied<'_, V> {
    // SAFETY: the detached slot retains this exact initialized payload field.
    let value = unsafe { ptr::addr_of_mut!((*slot.value().cast::<group::Entry<V>>()).value) };
    slot.forget();
    // SAFETY: metadata has retired, and the original exclusive slot loan
    // prevents reuse until this final payload's owner is consumed.
    unsafe { slot::raw::Vacant::new(&mut *value.cast::<mem::MaybeUninit<V>>()).assume_init() }
}
