use crate::depot::{
    self,
    arena::linked::{self, fifo, fifo::ends},
};
use crate::mem::slot;
use std::{cell, marker, mem, ptr};

#[must_use = "a detached slot retains its sole return entitlement"]
pub(super) struct Slot<T, H: linked::Source<T>, Tag, const LIVE: bool> {
    owner: H,
    index: linked::raw::Index<Tag>,
    value: marker::PhantomData<T>,
}

impl<T, H: linked::Source<T>, Tag, const LIVE: bool> Slot<T, H, Tag, LIVE> {
    pub(super) unsafe fn new(owner: H, index: linked::raw::Index<Tag>) -> Self {
        Self {
            owner,
            index,
            value: marker::PhantomData,
        }
    }

    pub(super) fn node(&self) -> &linked::raw::Node<T> {
        unsafe { self.owner.store().slot(self.index.raw()) }
    }

    pub(super) unsafe fn into_parts(self) -> (H, linked::raw::Index<Tag>) {
        let slot = mem::ManuallyDrop::new(self);
        (unsafe { ptr::read(&slot.owner) }, slot.index)
    }
}

impl<'s, T, Tag, const TRACK: bool> Slot<T, linked::raw::Borrow<'s, T, TRACK>, Tag, true> {
    fn removed(self) -> linked::raw::Removed<'s, T, linked::raw::Borrow<'s, T, TRACK>, Tag, true> {
        let (linked::raw::Borrow(store), index) = unsafe { self.into_parts() };
        unsafe { linked::raw::Removed::new(store, index) }
    }
}

impl<T, H: linked::Source<T>, Tag, const LIVE: bool> Drop for Slot<T, H, Tag, LIVE> {
    fn drop(&mut self) {
        unsafe { linked::raw::Removed::<T, H, Tag, LIVE>::new(self.owner.store(), self.index) }
            .release();
    }
}

#[must_use]
#[repr(transparent)]
pub struct Live<T, H: linked::Source<T>, Tag = ()>(Slot<T, H, Tag, true>);

impl<T, H: linked::Source<T>, Tag> Live<T, H, Tag> {
    /// # Safety
    /// The owner retains this detached initialized node and its sole return entitlement.
    pub(crate) unsafe fn detached(owner: H, index: linked::raw::Index<Tag>) -> Self {
        Self(unsafe { Slot::new(owner, index) })
    }

    pub(super) fn claim<const BRANCH: u8>(
        debit: linked::raw::Debit<H>,
        value: impl crate::mem::raw::Convert<T, BRANCH>,
    ) -> Self {
        let (owner, index) =
            unsafe { debit.place::<T, Tag, BRANCH>(linked::raw::Index::NONE, value) };
        unsafe { Self::detached(owner, index) }
    }

    pub fn get(&self) -> &T {
        unsafe { self.0.node().value() }
    }

    pub fn append_ends(
        proof: depot::raw::Proof<
            (Self, &mut ends::Exclusive<linked::raw::Index<Tag>>),
            fifo::Insert<false>,
        >,
    ) {
        let (node, ends) = proof.into_inner();
        unsafe { ends.append_end(node.0.owner.store(), node.0.index) };
        mem::forget(node);
    }
}

impl<T, Tag, const TRACK: bool> Live<T, linked::raw::Bound<'_, T, Tag, TRACK>, Tag> {
    pub fn publish<const FRONT: bool>(mut self) {
        let index = self.0.index;
        if FRONT {
            let old = self.0.owner.state.links.head_raw();
            let empty = old == linked::raw::Index::NONE;
            if !empty {
                self.0.node().next.set(old.raw());
            }
            ends::publish::<true, _>(
                cell::Cell::from_mut(&mut self.0.owner.state.links.0),
                index,
                index,
                empty,
            );
        } else {
            let owner = &mut self.0.owner;
            unsafe { owner.state.links.append_end(owner.store, index) };
        }
        self.0.owner.state.len = self.0.owner.state.len.wrapping_add(1);
        mem::forget(self);
    }
}

impl<'a, T, M: Copy> Live<(T, M), linked::raw::Borrow<'a, (T, M), false>> {
    pub fn take_with<G>(self, held: G) -> (T, linked::raw::Seat<'a, (T, M), G>) {
        let (owner, index) = unsafe { self.0.into_parts() };
        let row = unsafe { owner.0.slot(index.raw()) };
        row.next.set(index.raw());
        let value = unsafe { ptr::addr_of!((*row.value_ptr()).0).read() };
        let slot = unsafe { linked::raw::Vacant::detached(owner, index) };
        (value, linked::raw::Seat { slot, held })
    }
}

impl<T, M: Copy, Tag, const TRACK: bool> Live<(T, M), linked::raw::Borrow<'_, (T, M), TRACK>, Tag> {
    /// Moves the payload to its final storage and returns this slot.
    pub fn take_into<'p, H, B>(
        self,
        mut place: slot::Vacant<'p, linked::raw::Retained<T, H>, B>,
        held: H,
    ) -> slot::Occupied<'p, linked::raw::Retained<T, H>, B> {
        let row = self.0.removed();
        let target = place.as_mut_ptr();
        // SAFETY: this detached pair owns T; Copy metadata needs no destruction.
        unsafe {
            ptr::addr_of_mut!((*target).held).write(held);
            ptr::addr_of_mut!((*target).value).write(ptr::addr_of!((*row.value_ptr()).0).read());
            row.empty().release();
            slot::raw::Guard::assume_init(place)
        }
    }
}

impl<T, Tag, const TRACK: bool> Live<T, linked::raw::Borrow<'_, T, TRACK>, Tag> {
    pub fn into_inner(self) -> T {
        self.0.removed().pop()
    }
}

impl<'a, T, Tag> Live<T, &'a linked::raw::Store<T>, Tag> {
    pub fn get_mut(&mut self) -> &mut T {
        unsafe { &mut *self.0.node().value_ptr() }
    }

    pub(crate) fn take(self) -> (T, linked::raw::Vacant<T, &'a linked::raw::Store<T>, Tag>) {
        let (store, index) = unsafe { self.0.into_parts() };
        unsafe {
            linked::raw::Removed::<T, linked::raw::Borrow<'_, T, true>, Tag, true>::new(
                store, index,
            )
        }
        .vacate()
    }

    /// # Safety
    /// Transfer this initialized slot into a topology retaining the original store.
    pub(crate) unsafe fn into_index(self) -> linked::raw::Index<Tag> {
        let index = self.0.index;
        mem::forget(self);
        index
    }

    /// Publishes the initialized claim into the FIFO proved to retain its exact store.
    pub fn push_back(proof: depot::raw::Proof<(Self, &mut fifo::Fifo<Tag>), fifo::Insert<false>>) {
        let (claim, state) = proof.into_inner();
        let (store, index) = unsafe { claim.0.into_parts() };
        let owner = linked::raw::Bound::<_, _, true> { store, state };
        unsafe { Live::detached(owner, index) }.publish::<false>()
    }
}
