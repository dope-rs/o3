use std::{cell, mem};

use crate::depot::{
    self,
    arena::linked::{self, fifo},
    capacity,
    queue::pool::fair::{self, Gate, Lanes, State},
};

pub(super) fn resolve<'a, 'd, T, S>(
    source: depot::raw::Proof<(&'a Lanes<'d, T, S>, usize), capacity::Physical>,
) -> fair::raw::Binding<'a, 'd, T, S> {
    let (owner, index) = source.into_inner();
    // SAFETY: the retained physical proof bounds this index in the original
    // owner, whose fixed lanes stay initialized for its complete borrow.
    let slot = unsafe { owner.inner.slots().get_unchecked(index) };
    fair::raw::Binding { owner, slot }
}

pub(super) const fn index<T, S>(binding: fair::raw::Binding<'_, '_, T, S>) -> capacity::Count {
    // SAFETY: bind retains this initialized slot's immutable original index.
    unsafe { (*binding.slot.get()).state.index }
}

pub(super) fn slot<'a, 'd, T, S>(
    binding: fair::raw::Binding<'a, 'd, T, S>,
    _: &'a Gate<'d>,
) -> &'a depot::raw::QueueSlot<State<S>> {
    unsafe { &*binding.slot.get() }
}

pub(super) fn held<'a, T, S>(
    binding: fair::raw::Binding<'a, '_, T, S>,
) -> &'a cell::Cell<capacity::Count> {
    // SAFETY: this field is disjoint from value loans protected by the
    // matching region token; no shared borrow of the whole state is formed.
    unsafe { &(*binding.slot.get()).state.held }
}

pub(super) fn first<'d, T, S>(
    binding: fair::raw::Binding<'_, 'd, T, S>,
    _: &mut Gate<'d>,
) -> Option<linked::raw::Index> {
    unsafe { (*binding.slot.get()).queue.links.head() }
}

pub(super) fn value<'a, T, S>(front: &'a fair::raw::Front<'_, '_, '_, T, S>) -> &'a T {
    // SAFETY: the original exclusive queue retains this initialized head.
    unsafe { front.binding.owner.inner.store().value(front.index) }
}

pub(super) fn head<'a, 's, T, S>(
    front: fair::raw::Front<'a, 's, '_, T, S>,
) -> depot::raw::Front<'a, 's, T, false, fifo::Fifo> {
    // SAFETY: the retained loan excludes this queue and its live values;
    // the disjoint fair state remains accessible without the token.
    unsafe {
        let queue = &mut (*front.binding.slot.get()).queue;
        depot::raw::Front::new(front.binding.owner.inner.store(), queue, front.index)
    }
}

pub(super) fn state<'a, 'd, T, S>(
    permit: &'a fair::raw::Permit<'_, 'd, T, S>,
    _: &'a mut Gate<'d>,
) -> &'a mut S {
    unsafe { &mut (*permit.binding.slot.get()).state.value }
}

pub(super) fn claim<'a, 'd, T, S, const BRANCH: u8>(
    permit: fair::raw::Permit<'a, 'd, T, S>,
    _: &'a mut Gate<'d>,
    value: impl crate::mem::raw::Convert<T, BRANCH>,
) -> linked::raw::Live<T, linked::raw::Bound<'a, T, (), false>> {
    let binding = mem::ManuallyDrop::new(permit).binding;
    // SAFETY: the consumed permit transfers its unit to this lane's ready value.
    unsafe {
        let queue = &mut (*binding.slot.get()).queue;
        let owner = linked::raw::Bound::new(queue, binding.owner.inner.store());
        linked::raw::Vacant::insert_one::<BRANCH>(owner, value)
    }
}
