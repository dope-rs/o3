use std::{cell, mem};

use crate::{
    alloc::array,
    depot::{arena, capacity, queue::links},
};

#[derive(Clone, Copy)]
pub enum StagedPhase {
    Vacant,
    Queued,
    Parked,
}

/// Raw fields governed by the original slot's initialization and exclusive loans.
#[repr(C)]
pub struct StagedNode<K, Q, P> {
    value: cell::UnsafeCell<mem::MaybeUninit<arena::raw::StagedValue<K, Q, P>>>,
    pub hook: links::Hook,
    pub phase: cell::Cell<StagedPhase>,
}

impl<K, Q, P> StagedNode<K, Q, P> {
    pub fn init<S>(
        mut block: array::Block<mem::MaybeUninit<Self>, capacity::Count, S>,
    ) -> array::Block<Self, capacity::Count, S> {
        for (index, node) in block.iter_mut().enumerate() {
            Self::write(node, index as u32);
        }
        // SAFETY: Count bounds every index; the pass initialized the complete extent.
        unsafe { block.assume_init() }
    }

    pub fn write(storage: &mut mem::MaybeUninit<Self>, index: u32) -> &mut Self {
        let node = storage.as_mut_ptr();
        // SAFETY: value is MaybeUninit; only the two metadata fields need initialization.
        unsafe {
            (&raw mut (*node).hook).write(links::Hook::vacant(index, links::Index::END));
            (&raw mut (*node).phase).write(cell::Cell::new(StagedPhase::Vacant));
            &mut *node
        }
    }

    /// # Safety
    /// This exclusive queued node retains K/Q; no observer intervenes before destination publication.
    #[inline(always)]
    pub unsafe fn replace_parked(&self, value: P) -> Q {
        let previous = unsafe { self.queued_ptr().read() };
        unsafe { self.publish_parked(value) };
        previous
    }

    /// # Safety
    /// This exclusive queued node retains K/Q through destination publication.
    #[inline(always)]
    pub unsafe fn set_parked(&self, value: P)
    where
        Q: Copy,
    {
        unsafe { self.publish_parked(value) };
    }

    #[inline(always)]
    unsafe fn publish_parked(&self, value: P) {
        unsafe { self.parked_ptr().write(value) };
        self.phase.set(StagedPhase::Parked);
    }

    /// # Safety
    /// This exclusive parked node retains K/P; no observer intervenes before destination publication.
    #[inline(always)]
    pub unsafe fn replace_queued(&self, value: Q) -> P {
        let previous = unsafe { self.parked_ptr().read() };
        unsafe { self.queued_ptr().write(value) };
        self.phase.set(StagedPhase::Queued);
        previous
    }

    /// Projects storage; the original slot loan governs every access and consumption.
    pub fn key_ptr(&self) -> *mut K {
        let payload = self.value.get().cast::<arena::raw::StagedValue<K, Q, P>>();
        // SAFETY: this projects a field without borrowing an uninitialized key.
        unsafe { (&raw mut (*payload).key).cast() }
    }

    fn value_ptr(&self) -> *mut arena::raw::Value<Q, P> {
        let payload = self.value.get().cast::<arena::raw::StagedValue<K, Q, P>>();
        // SAFETY: this projects the original union without selecting or borrowing a member.
        unsafe { &raw mut (*payload).value }
    }

    /// Projects Q storage; reads require initialized Q under the original slot loan.
    pub fn queued_ptr(&self) -> *mut Q {
        self.value_ptr().cast()
    }

    /// Projects P storage; reads require initialized P under the original slot loan.
    pub fn parked_ptr(&self) -> *mut P {
        self.value_ptr().cast()
    }

    /// # Safety
    /// The caller exclusively owns this initialized key and Q, and consumes them once.
    pub unsafe fn drop_queued(&self) {
        unsafe {
            self.key_ptr().drop_in_place();
            self.queued_ptr().drop_in_place();
        }
    }

    /// # Safety
    /// The caller exclusively owns this initialized key and P, and consumes them once.
    pub unsafe fn drop_parked(&self) {
        unsafe {
            self.key_ptr().drop_in_place();
            self.parked_ptr().drop_in_place();
        }
    }
}
