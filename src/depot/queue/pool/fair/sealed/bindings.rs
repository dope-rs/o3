use std::{cell, marker, mem, num::NonZero};

use crate::{
    alloc,
    base::cell::region,
    depot::{
        self,
        arena::linked,
        capacity,
        queue::pool::{
            self,
            fair::{
                Gate, Slot, State,
                sealed::{refund, try_charge},
            },
        },
    },
    mem::credit::fair,
};

pub struct Lanes<'d, T, S = ()> {
    inner: depot::raw::QueueBlock<T, Slot<S>, NonZero<u32>>,
    domain: marker::PhantomData<*mut &'d Gate<'d>>,
}

/// One fair lane retaining its exact owner and exclusive region brand.
pub struct Binding<'a, 'd, T, S = ()> {
    owner: &'a Lanes<'d, T, S>,
    slot: &'a Slot<S>,
}

impl<'d, T, S> Lanes<'d, T, S> {
    pub fn try_new(plan: pool::Plan<NonZero<u32>>, _: &Gate<'d>) -> Result<Self, alloc::Error>
    where
        S: Default,
    {
        Ok(Self {
            inner: plan.try_block()?,
            domain: marker::PhantomData,
        })
    }

    /// The admitted nonzero extent of this owner's immutable lane domain.
    pub const fn capacity(&self) -> NonZero<u32> {
        self.inner.count()
    }

    pub fn bind(&self, lane: usize) -> Option<Binding<'_, 'd, T, S>> {
        let slot = self.inner.slots().get(lane)?;
        Some(Binding { owner: self, slot })
    }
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
        let (owner, index) = source.into_inner();
        // SAFETY: the retained physical proof bounds this index in the original
        // owner, whose fixed lanes stay initialized for its complete borrow.
        let slot = unsafe { owner.inner.slots().get_unchecked(index) };
        Self { owner, slot }
    }

    pub fn view<'t>(self, _: &'t Gate<'d>) -> pool::View<'t, T, State<S>, false>
    where
        'a: 't,
    {
        pool::View::new(self.owner.inner.store(), unsafe { &*self.slot.get() })
    }

    fn held(self) -> &'a cell::Cell<capacity::Count> {
        // SAFETY: this field is disjoint from value loans protected by the
        // matching region token; no shared borrow of the whole state is formed.
        unsafe { &(*self.slot.get()).state.held }
    }

    /// The original slot capacity excludes u32::MAX and bounds the held count.
    pub fn reserve(self) -> Result<Permit<'a, 'd, T, S>, fair::Cause<usize>> {
        let held = self.held();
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
            index: unsafe { (*self.slot.get()).queue.links.head()? },
            loan: marker::PhantomData,
        };
        Some((front, region::Cells::from_token(token)))
    }
}

impl<'source, 'd, T, S> Front<'_, 'source, 'd, T, S> {
    pub fn get(&self) -> &T {
        // SAFETY: the original exclusive queue retains this initialized head.
        unsafe { self.binding.owner.inner.store().value(self.index) }
    }

    pub fn take(self) -> (T, Permit<'source, 'd, T, S>) {
        let binding = self.binding;
        // SAFETY: the retained loan excludes this queue and its live values;
        // the disjoint fair state remains accessible without the token.
        let front = unsafe {
            let queue = &mut (*binding.slot.get()).queue;
            depot::raw::Front::<T, false, _>::new(binding.owner.inner.store(), queue, self.index)
        };
        (front.pop(), Permit { binding })
    }
}

impl<'d, T, S> Permit<'_, 'd, T, S> {
    pub fn state_mut<'b>(&'b self, _: &'b mut Gate<'d>) -> &'b mut S {
        unsafe { &mut (*self.binding.slot.get()).state.value }
    }

    pub fn insert<const FRONT: bool, const BRANCH: u8>(
        self,
        _: &mut Gate<'d>,
        value: impl crate::mem::raw::Convert<T, BRANCH>,
    ) {
        let binding = mem::ManuallyDrop::new(self).binding;
        // SAFETY: the consumed permit transfers its unit to this lane's ready value.
        unsafe {
            let queue = &mut (*binding.slot.get()).queue;
            let owner = linked::raw::Bound::<_, _, false>::new(queue, binding.owner.inner.store());
            linked::raw::Vacant::insert_one::<BRANCH>(owner, value).publish::<FRONT>();
        }
    }
}

impl<T, S> Drop for Permit<'_, '_, T, S> {
    fn drop(&mut self) {
        let held = self.binding.held();
        let left = held.get().raw() - 1;
        held.set(capacity::Count::new(left));
        refund(left, &self.binding.owner.inner.store().available);
    }
}

const _: () = {
    const WORD: usize = mem::size_of::<usize>();
    assert!(mem::size_of::<Lanes<'static, u64>>() == 5 * WORD);
    let _: [(); 2 * WORD] = [(); mem::size_of::<State<u64>>()];
    let _: [(); 2 * WORD] = [(); mem::size_of::<Binding<'_, '_, u64>>()];
    let _: [(); 2 * WORD] = [(); mem::size_of::<Permit<'_, '_, u64>>()];
    let _: [(); 2 * WORD] = [(); mem::size_of::<Option<Permit<'_, '_, u64>>>()];
};
