use std::{
    mem, ops,
    ptr::{self, NonNull},
};

use crate::depot::{
    array::{Index, init},
    queue::{
        group::{self, sealed::trees},
        indexed::slab::phase,
        links,
    },
};

use crate::mem::slot;

/// Holds the exact slots and owner bindings until publication or cancellation.
pub struct Entry<'a, V, const LANES: usize, const N: usize = 1> {
    ledger: &'a mut group::Ledger<V, LANES>,
    indices: [links::Index; N],
    lanes: [Index<LANES>; N],
    bindings: [trees::Binding; N],
}

impl<V, const LANES: usize, const N: usize> Drop for Entry<'_, V, LANES, N> {
    fn drop(&mut self) {
        for (&index, &lane) in self.indices.iter().zip(&self.lanes) {
            drop(group::Vacant {
                core: &mut self.ledger.entries,
                index,
                phase: phase::Target(lane),
            });
        }
        self.ledger.map.cancel(&self.bindings);
    }
}

impl<'a, V, const LANES: usize, const N: usize> Entry<'a, V, LANES, N> {
    pub(super) fn new(
        batch: group::Batch<'a, V, LANES, N>,
        owners: [(Index<LANES>, u64); N],
    ) -> Result<Self, group::Error<LANES>> {
        let ledger = batch.ledger;
        let mut storage = mem::MaybeUninit::uninit();
        let bound = match init::Guard::<trees::Binding, N>::new(&mut storage).next() {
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
        let bindings = bound.into_array();
        // SAFETY: Batch retained this exclusive ledger after admitting N vacancies.
        let indices = unsafe { ledger.entries.block.claim() };
        Ok(Self {
            ledger,
            indices,
            lanes: owners.map(|owner| owner.0),
            bindings,
        })
    }

    /// # Safety
    /// index is below N. The pointer is used only while this reservation is retained;
    /// each written value remains the caller's responsibility until assume_init.
    pub unsafe fn value_ptr(&mut self, index: usize) -> NonNull<V> {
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

    pub fn insert(self, values: [V; N]) {
        self.insert_with(values, |_lane, _value| {});
    }

    /// Visits each initialized destination in input order before publishing the batch.
    pub fn insert_with<T: Into<V>>(
        mut self,
        values: [T; N],
        mut stored: impl FnMut(Index<LANES>, &V),
    ) {
        let mut index = 0;
        let _: [(); N] = values.map(|value| {
            let lane = self.lanes[index];
            // SAFETY: the array visits each of these N exclusive vacancies exactly once.
            let slot = unsafe { self.value_ptr(index).cast::<mem::MaybeUninit<V>>().as_mut() };
            stored(lane, slot.write(value.into()));
            index += 1;
        });
        // SAFETY: every reserved value was initialized exactly once above.
        unsafe { self.assume_init() };
    }

    /// # Safety
    /// Every reserved V was initialized exactly once and all value loans have ended.
    pub unsafe fn assume_init(self) {
        let mut this = mem::ManuallyDrop::new(self);
        let Self {
            ledger,
            indices,
            lanes,
            bindings,
        } = &mut *this;
        for ((&index, &lane), binding) in indices.iter().zip(lanes.iter()).zip(bindings.iter()) {
            let slot = group::Vacant {
                core: &mut ledger.entries,
                index,
                phase: phase::Target(lane),
            };
            let value = slot.value().cast::<group::Entry<V>>();
            // SAFETY: V is initialized; these disjoint fields complete its exact record.
            unsafe {
                ptr::addr_of_mut!((*value).owner).write(trees::Node::new(binding.owner.index()));
                ptr::addr_of_mut!((*value).owner_next).write(None);
            }
            // SAFETY: this complete record retains its exact unpublished slot.
            let slot = unsafe { slot.assume_init() };
            let key = slot.key();
            let (core, _) = slot.into_owner();
            let entry = ledger.map.get_mut(&binding.owner);
            match lane
                .get_mut(&mut entry.tails)
                .replace(trees::Node::inserted(key))
            {
                Some(previous) => {
                    previous.bind(core).as_mut().owner_next = Some(trees::Node::inserted(key));
                }
                None => *lane.get_mut(&mut entry.heads) = Some(trees::Node::inserted(key)),
            }
            *lane.get_mut(&mut ledger.lane_lengths) += 1;
        }
    }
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
