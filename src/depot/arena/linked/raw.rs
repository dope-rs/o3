use crate::{
    alloc,
    base::num::bounded,
    depot::{
        self,
        arena::linked::{self, fifo, fifo::ends, head},
        capacity,
        queue::pool::Fifo,
    },
};
use std::{cell, marker, mem, num::NonZero, ptr};

/// Access to one exact linked-slot region without owning its allocation.
#[derive(Debug)]
pub struct Store<T> {
    slots: ptr::NonNull<mem::MaybeUninit<Node<T>>>,
    capacity: Capacity<T>,
    initialized: cell::Cell<u32>,
    free: cell::Cell<u32>,
    pub(in crate::depot) available: cell::Cell<u32>,
    ownership: marker::PhantomData<T>,
}

/// Moving the descriptor preserves its region pointer and resident addresses.
impl<T> Unpin for Store<T> {}

impl<T> Store<T> {
    pub(crate) const END: u32 = u32::MAX;

    pub const fn capacity(&self) -> Capacity<T> {
        self.capacity
    }

    pub const fn pointer(&self) -> ptr::NonNull<Node<T>> {
        self.slots.cast()
    }

    /// # Safety
    /// `index` is below this region's initialized prefix.
    pub(crate) unsafe fn slot(&self, index: u32) -> &Node<T> {
        unsafe { (&*self.slots.as_ptr().add(index as usize)).assume_init_ref() }
    }

    pub(crate) fn available(&self) -> usize {
        self.available.get() as usize
    }

    /// Returns this store's already-debited slot credits.
    pub(in crate::depot::arena::linked) fn refund(&self, count: u32) {
        self.available.set(self.available.get().wrapping_add(count));
    }

    pub(crate) fn check(&self, count: capacity::Count) -> Result<(), capacity::Shortage> {
        let room = self.available.get();
        if count.raw() > room {
            return Err(capacity::Shortage {
                // SAFETY: demand exceeding the available count is nonzero.
                requested: unsafe { NonZero::new_unchecked(count.get()) },
                available: room as usize,
            });
        }
        Ok(())
    }

    pub(in crate::depot::arena::linked) fn debit(&self, count: capacity::Count) {
        self.available
            .set(self.available.get().wrapping_sub(count.raw()));
    }

    /// # Safety
    /// One slot was debited. A supplied link names the final next in this store
    /// or its end. In that case initialize the returned slot immediately.
    pub(in crate::depot::arena::linked) unsafe fn claim<Tag>(
        &self,
        next: Option<Index<Tag>>,
    ) -> (Index<Tag>, *mut mem::MaybeUninit<T>) {
        let next = next.map(Index::raw);
        let free = self.free.get();
        let (index, node) = if free == Self::END {
            let index = self.initialized.get();
            let node = unsafe { self.slots.as_ptr().add(index as usize) };
            unsafe { node.write(mem::MaybeUninit::new(Node::vacant(next.unwrap_or(index)))) };
            self.initialized.set(index + 1);
            (index, unsafe { (&*node).assume_init_ref() })
        } else {
            let node = unsafe { self.slot(free) };
            self.free.set(node.next.replace(next.unwrap_or(free)));
            (free, node)
        };
        (Index::new(index), node.value.get())
    }

    pub(in crate::depot::arena::linked) fn recycle(
        &self,
        index: u32,
        node: &Node<T>,
        refund: bool,
    ) {
        node.next.set(self.free.replace(index));
        if refund {
            self.refund(1);
        }
    }

    /// # Safety
    /// The caller solely owns this detached live slot with this exact TRACK policy.
    pub(crate) unsafe fn take<Tag, const TRACK: bool>(&self, index: Index<Tag>) -> T {
        let node = unsafe { self.slot(index.raw()) };
        let value = unsafe { (&*node.value.get()).assume_init_read() };
        self.recycle(index.raw(), node, TRACK);
        value
    }

    /// Returns one live slot's next.
    /// # Safety
    /// `index` belongs to the calling topology in this region.
    pub(crate) unsafe fn next<Tag>(&self, index: Index<Tag>) -> Index<Tag> {
        unsafe { self.slot(index.raw()) }.next()
    }

    /// Replaces one live slot's next.
    /// # Safety
    /// `index` is live and `next` is empty or live in the same topology domain.
    pub(crate) unsafe fn set_next<Tag>(&self, index: Index<Tag>, next: Index<Tag>) {
        unsafe { self.slot(index.raw()) }.next.set(next.raw());
    }

    /// Borrows one live value.
    /// # Safety
    /// The owner borrow prevents mutation or release of `index`.
    pub(crate) unsafe fn value<Tag>(&self, index: Index<Tag>) -> &T {
        unsafe { &*self.value_ptr(index) }
    }

    /// Projects the address of one live value without creating a reference.
    /// # Safety
    /// `index` is live; reference aliases must derive from its exact owner.
    pub(crate) unsafe fn value_ptr<Tag>(&self, index: Index<Tag>) -> *mut T {
        unsafe { self.slot(index.raw()) }.value_ptr()
    }

    /// # Safety
    /// Every live value is solely owned and every region loan has ended.
    /// Do not access any value through this store after this terminal operation.
    pub unsafe fn drop_values(&mut self) {
        if !mem::needs_drop::<T>() {
            return;
        }
        let mut free = self.free.get();
        while free != Self::END {
            let slot = unsafe { self.slot(free) };
            free = slot.next.replace(free);
        }
        for offset in 0..self.initialized.get() {
            let slot =
                unsafe { (&mut *self.slots.as_ptr().add(offset as usize)).assume_init_mut() };
            if slot.next.get() != offset {
                unsafe { (&mut *slot.value.get()).assume_init_drop() };
            }
        }
    }
}

impl<T> linked::Sealed<T> for &Store<T> {}

impl<T, Tag> Reserve<T, &Store<T>, Tag> {
    /// # Safety
    /// The distinct source solely owns this nonempty chain of the reserved length.
    /// Conversion returns normally without observing or changing either store.
    pub(crate) unsafe fn move_from(
        self,
        source: &Store<impl Into<T>>,
        links: ends::Exclusive<Index<Tag>>,
    ) -> ends::Exclusive<Index<Tag>> {
        let mut output = ends::Exclusive::empty();
        // SAFETY: the entire input is transferred before the empty destination.
        unsafe {
            self.move_through::<false>(source, links.head_raw(), links.tail_raw(), &mut output)
        };
        output
    }

    /// # Safety
    /// The distinct source solely owns the reserved run and retains its suffix. The destination has a tail when NONEMPTY.
    /// Conversion returns normally without observing or changing either store.
    pub(crate) unsafe fn move_through<const NONEMPTY: bool>(
        self,
        source: &Store<impl Into<T>>,
        head: Index<Tag>,
        stop: Index<Tag>,
        suffix: &mut ends::Exclusive<Index<Tag>>,
    ) {
        let reserve = mem::ManuallyDrop::new(self);
        let store = reserve.owner;
        let after = suffix.head_raw();
        // SAFETY: the reservation covers the run and this is the store's current fresh frontier.
        let (first, last) = unsafe {
            store.move_run::<false, _>(
                source,
                (head, stop),
                after.raw(),
                reserve.remaining,
                store.initialized.get(),
            )
        };
        let tail = if !NONEMPTY && after == Index::NONE {
            last
        } else {
            suffix.tail_raw()
        };
        // SAFETY: these ends now cover the transferred run and its original suffix.
        *suffix = unsafe { ends::Exclusive::from_ends(first, tail) };
    }
}

impl<T> Store<T> {
    /// # Safety
    /// The distinct source owns exactly count live slots. The target admits the run and next; PRIVATE retains fresh and publishes the prefix, otherwise the reservation debited it.
    /// Conversion returns normally without observing or changing either store.
    pub(crate) unsafe fn move_run<const PRIVATE: bool, Tag>(
        &self,
        source: &Store<impl Into<T>>,
        (head, stop): (Index<Tag>, Index<Tag>),
        after: u32,
        count: u32,
        fresh: u32,
    ) -> (Index<Tag>, Index<Tag>) {
        let end = Self::END;
        let input = source.slots.as_ptr();
        let output = self.slots.as_ptr().cast::<Node<T>>();
        let mut free = if PRIVATE { end } else { self.free.get() };
        let first = if free == end { fresh } else { free };
        let head = head.raw();
        let stop = stop.raw();
        let mut read = head;
        let (last, tail) = 'moved: {
            if free != end {
                loop {
                    // SAFETY: these distinct live and free partitions own the two slots.
                    let from = unsafe { (&*input.add(read as usize)).assume_init_ref() };
                    let to = unsafe { &*output.add(free as usize) };
                    unsafe { to.value_ptr().write(from.value_ptr().read().into()) };
                    let next = to.next.get();
                    if read == stop {
                        if next != after {
                            to.next.set(after);
                        }
                        self.free.set(next);
                        break 'moved (free, &from.next);
                    }
                    read = from.next.get();
                    if next == end {
                        to.next.set(fresh);
                        self.free.set(end);
                        break;
                    }
                    free = next;
                }
            }
            let mut index = fresh;
            loop {
                // SAFETY: each remaining source slot owns one value and the reservation
                // covers the same number of uninitialized destination slots.
                let from = unsafe { (&*input.add(read as usize)).assume_init_ref() };
                let next = index + 1;
                unsafe {
                    Node::write(
                        output.add(index as usize),
                        from.value_ptr().read().into(),
                        if read == stop { after } else { next },
                    )
                };
                if read == stop {
                    if !PRIVATE {
                        self.initialized.set(next);
                    }
                    break 'moved (index, &from.next);
                }
                read = from.next.get();
                index = next;
            }
        };
        tail.set(source.free.replace(head));
        source.refund(count);
        (Index::new(first), Index::new(last))
    }
}

impl<T> linked::Source<T> for &Store<T> {
    fn store(&self) -> &Store<T> {
        self
    }
}

const _: () = assert!(mem::size_of::<Store<u64>>() == 3 * mem::size_of::<usize>());

#[repr(C)]
pub struct Node<T> {
    pub(in crate::depot::arena::linked) value: cell::UnsafeCell<mem::MaybeUninit<T>>,
    pub(in crate::depot::arena::linked) next: cell::Cell<u32>,
}

impl<T> Node<T> {
    pub(crate) fn value_ptr(&self) -> *mut T {
        self.value.get().cast()
    }

    pub(crate) fn next<Tag>(&self) -> Index<Tag> {
        Index::new(self.next.get())
    }

    /// # Safety
    /// The caller exclusively initializes this unpublished slot. Its value and link
    /// must both be initialized before extending the live prefix.
    pub(crate) unsafe fn parts(node: *mut Self) -> (*mut T, *mut u32) {
        unsafe {
            (
                (&raw mut (*node).value).cast(),
                (&raw mut (*node).next).cast(),
            )
        }
    }

    /// # Safety
    /// The caller owns this uninitialized slot and establishes its next before publication.
    pub(crate) unsafe fn write(node: *mut Self, value: T, next: u32) {
        let (slot, link) = unsafe { Self::parts(node) };
        unsafe {
            slot.write(value);
            link.write(next);
        }
    }

    pub(crate) const fn vacant(index: u32) -> Self {
        Self {
            value: cell::UnsafeCell::new(mem::MaybeUninit::uninit()),
            next: cell::Cell::new(index),
        }
    }
}

/// A slot count whose exact allocation layout has been validated.
#[repr(transparent)]
#[derive(Debug)]
pub struct Capacity<T> {
    /// The absent-link sentinel is excluded from every admitted extent.
    raw: bounded::raw::U32<0, { u32::MAX - 1 }>,
    value: marker::PhantomData<fn(T) -> T>,
}

impl<T> Capacity<T> {
    /// # Safety
    /// The base owns this admitted uninitialized extent and outlives every store loan.
    /// Destroy its live values before returning the allocation.
    pub const unsafe fn bind(self, base: ptr::NonNull<Node<T>>) -> Store<T> {
        Store {
            slots: base.cast(),
            capacity: self,
            initialized: cell::Cell::new(0),
            free: cell::Cell::new(Store::<T>::END),
            available: cell::Cell::new(self.get()),
            ownership: marker::PhantomData,
        }
    }

    pub fn new(capacity: usize) -> Result<Self, alloc::Overflow> {
        let raw = bounded::raw::U32::from_usize(capacity).ok_or(alloc::Overflow)?;
        alloc::raw::Layout::<Node<T>>::try_layout(raw.into_usize())?;
        Ok(Self {
            raw,
            value: marker::PhantomData,
        })
    }

    pub(crate) const fn get(self) -> u32 {
        self.raw.get()
    }

    pub(crate) const fn len(self) -> usize {
        self.raw.get() as usize
    }

    pub fn bundle(self) -> alloc::raw::Bundle<alloc::raw::Layout<Node<T>>> {
        use alloc::raw::Bundle;

        unsafe { Bundle::root::<Node<T>>(self.len()) }
    }
}

impl<T> Clone for Capacity<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Capacity<T> {}

const _: () = assert!(mem::size_of::<Capacity<u64>>() == mem::size_of::<u32>());
const _: () = assert!(mem::size_of::<Node<u64>>() == 2 * mem::size_of::<u64>());

#[must_use]
#[repr(transparent)]
pub struct Vacant<T, H: linked::Source<T>, Tag = ()>(Slot<T, H, Tag, false>);
#[must_use]
#[repr(transparent)]
pub struct Live<T, H: linked::Source<T>, Tag = ()>(Slot<T, H, Tag, true>);

#[must_use = "a detached slot retains its sole return entitlement"]
struct Slot<T, H: linked::Source<T>, Tag, const LIVE: bool> {
    owner: H,
    index: Index<Tag>,
    value: marker::PhantomData<T>,
}

impl<T, H: linked::Source<T>, Tag, const LIVE: bool> Slot<T, H, Tag, LIVE> {
    /// # Safety
    /// The owner retains one debit without loans and a vacant or initialized node.
    unsafe fn new(owner: H, index: Index<Tag>) -> Self {
        Self {
            owner,
            index,
            value: marker::PhantomData,
        }
    }

    /// # Safety
    /// Transfer the slot, its initialization state and its sole return right to
    /// the original topology or reservation before exposing it to another caller.
    unsafe fn into_parts(self) -> (H, Index<Tag>) {
        let slot = mem::ManuallyDrop::new(self);
        (unsafe { ptr::read(&slot.owner) }, slot.index)
    }
}

impl<T, H: linked::Source<T>, Tag, const LIVE: bool> Drop for Slot<T, H, Tag, LIVE> {
    fn drop(&mut self) {
        let store = self.owner.store();
        let index = self.index.raw();
        let node = unsafe { store.slot(index) };
        if LIVE {
            // SAFETY: this slot retains the value and its address throughout destruction.
            unsafe { (&mut *node.value.get()).assume_init_drop() };
        }
        store.recycle(index, node, H::TRACK);
    }
}

impl<T, H: linked::Source<T>, Tag> Vacant<T, H, Tag> {
    /// # Safety
    /// The owner retains this detached uninitialized node and its sole return entitlement.
    pub(crate) unsafe fn detached(owner: H, index: Index<Tag>) -> Self {
        Self(unsafe { Slot::new(owner, index) })
    }

    /// # Safety
    /// This owner's store counts all available slots and the owner refunds each claim.
    pub(in crate::depot) unsafe fn try_reserve(owner: H) -> Option<Self> {
        if owner.store().available() == 0 {
            return None;
        }
        Some(unsafe { Self::reserve(owner) })
    }

    fn debit(owner: &H) {
        if H::TRACK {
            owner.store().debit(capacity::Count::new(1));
        }
    }

    /// # Safety
    /// This exact owner has one available slot.
    pub unsafe fn reserve(owner: H) -> Self {
        Self::debit(&owner);
        unsafe { Self::claim(owner) }
    }

    /// # Safety
    /// One already debited reservation is consumed from this exact store.
    pub(in crate::depot::arena::linked) unsafe fn claim(owner: H) -> Self {
        let (index, _) = unsafe { owner.store().claim(None) };
        unsafe { Self::detached(owner, index) }
    }

    /// # Safety
    /// This exact owner has one available slot.
    pub(crate) unsafe fn insert_one<const BRANCH: u8>(
        owner: H,
        value: impl crate::mem::raw::Convert<T, BRANCH>,
    ) -> Live<T, H, Tag> {
        Self::debit(&owner);
        unsafe { Live::claim::<BRANCH>(owner, value) }
    }

    /// # Safety
    /// This exact owner has one available slot, disjoint from `value`'s byte extent.
    pub(crate) unsafe fn copy_one(owner: H, value: &T) -> Live<T, H, Tag>
    where
        T: Copy,
    {
        Self::debit(&owner);
        let (index, slot) = unsafe { owner.store().claim(Some(Index::NONE)) };
        unsafe { slot.cast::<T>().copy_from_nonoverlapping(value, 1) };
        unsafe { Live::detached(owner, index) }
    }

    pub fn get_mut(&mut self) -> &mut mem::MaybeUninit<T> {
        let node = unsafe { self.0.owner.store().slot(self.0.index.raw()) };
        // SAFETY: this vacancy solely owns the exact uninitialized field.
        unsafe { &mut *node.value.get() }
    }

    /// # Safety
    /// This exact field contains an initialized T and retains no value loans.
    pub unsafe fn assume_init(self) -> Live<T, H, Tag> {
        let (owner, index) = unsafe { self.0.into_parts() };
        let node = unsafe { owner.store().slot(index.raw()) };
        node.next.set(Store::<T>::END);
        unsafe { Live::detached(owner, index) }
    }

    pub fn insert(self, value: T) -> Live<T, H, Tag> {
        let (owner, index) = unsafe { self.0.into_parts() };
        let node = unsafe { owner.store().slot(index.raw()) };
        unsafe { node.value.get().cast::<T>().write(value) };
        node.next.set(Store::<T>::END);
        unsafe { Live::detached(owner, index) }
    }
}

impl<T, H: linked::Source<T>, Tag> Live<T, H, Tag> {
    /// # Safety
    /// The owner retains this detached initialized node and its sole return entitlement.
    pub(crate) unsafe fn detached(owner: H, index: Index<Tag>) -> Self {
        Self(unsafe { Slot::new(owner, index) })
    }

    /// # Safety
    /// The exact store has one debited slot ready for immediate initialization.
    pub(in crate::depot::arena::linked) unsafe fn claim<const BRANCH: u8>(
        owner: H,
        value: impl crate::mem::raw::Convert<T, BRANCH>,
    ) -> Self {
        let (index, slot) = unsafe { owner.store().claim(Some(Index::NONE)) };
        unsafe { (*slot).write(crate::mem::raw::Convert::<T, BRANCH>::into(value)) };
        unsafe { Self::detached(owner, index) }
    }

    pub fn get(&self) -> &T {
        unsafe { self.0.owner.store().value(self.0.index) }
    }

    pub(crate) fn take(self) -> (T, Vacant<T, H, Tag>) {
        let (owner, index) = unsafe { self.0.into_parts() };
        let node = unsafe { owner.store().slot(index.raw()) };
        let value = unsafe { (&*node.value.get()).assume_init_read() };
        node.next.set(index.raw());
        (value, unsafe { Vacant::detached(owner, index) })
    }

    pub fn append_ends(
        proof: depot::raw::Proof<(Self, &mut ends::Exclusive<Index<Tag>>), fifo::Append>,
    ) {
        let (node, ends) = proof.into_inner();
        let (owner, index) = unsafe { node.0.into_parts() };
        unsafe { ends.append_end(owner.store(), index) };
    }

    /// # Safety
    /// The queue belongs to this exact store and the claim has no next.
    pub(in crate::depot) unsafe fn append_to(self, queue: &mut fifo::Fifo<Tag>) {
        let (owner, index) = unsafe { self.0.into_parts() };
        unsafe { queue.link::<_, false>(owner.store(), index) };
    }
}

impl<T, M: Copy, Tag, const TRACK: bool> Live<(T, M), Borrow<'_, (T, M), TRACK>, Tag> {
    /// Moves the payload to its final storage and returns this slot.
    pub fn take_into(self, place: &mut mem::MaybeUninit<T>) {
        let (Borrow(store), index) = unsafe { self.0.into_parts() };
        let node = unsafe { store.slot(index.raw()) };
        // SAFETY: this detached pair owns T; Copy metadata needs no destruction.
        unsafe {
            place
                .as_mut_ptr()
                .write(ptr::addr_of!((*node.value_ptr()).0).read());
        }
        store.recycle(index.raw(), node, TRACK);
    }
}

impl<T, Tag, const TRACK: bool> Live<T, Borrow<'_, T, TRACK>, Tag> {
    /// # Safety
    /// All owning fields have been consumed. No value loans or destruction or
    /// pin obligations remain.
    pub unsafe fn recycle(self) {
        let (Borrow(store), index) = unsafe { self.0.into_parts() };
        let index = index.raw();
        store.recycle(index, unsafe { store.slot(index) }, TRACK);
    }

    pub fn into_inner(self) -> T {
        let (Borrow(store), index) = unsafe { self.0.into_parts() };
        unsafe { store.take::<_, TRACK>(index) }
    }
}

impl<T, Tag> Live<T, &Store<T>, Tag> {
    /// # Safety
    /// Transfer this initialized slot into a topology retaining the original store.
    pub(crate) unsafe fn into_index(self) -> Index<Tag> {
        unsafe { self.0.into_parts() }.1
    }

    /// Publishes the initialized claim into the FIFO proved to retain its exact store.
    pub fn push_back(proof: depot::raw::Proof<(Self, &mut fifo::Fifo<Tag>), linked::Same>) {
        let (claim, queue) = proof.into_inner();
        unsafe { claim.append_to(queue) };
    }
}

impl<T, Tag, const TRACK: bool> crate::mem::Return for Vacant<T, Bound<'_, T, Tag, TRACK>, Tag> {
    type Item = T;

    fn return_item(self, item: T) {
        self.insert(item).publish::<true>();
    }
}

impl<'a, T, Tag> Vacant<T, &'a Store<T>, Tag> {
    pub(crate) fn try_new(store: &'a Store<T>) -> Option<Self> {
        unsafe { Self::try_reserve(store) }
    }
}

/// Exclusive proof that one exact node set has insertion capacity.
#[must_use]
pub struct Permit<'a, T, Tag> {
    pub(in crate::depot::arena::linked) store: &'a mut Store<T>,
    domain: marker::PhantomData<fn(Tag) -> Tag>,
}

impl<'a, T, Tag> Permit<'a, T, Tag> {
    pub(in crate::depot) fn try_new(store: &'a mut Store<T>) -> Option<Self> {
        if store.available() == 0 {
            return None;
        }
        Some(Self {
            store,
            domain: marker::PhantomData,
        })
    }

    /// Initializes the slot proved available by this permit.
    pub fn claim(self, value: T) -> Live<T, &'a Store<T>, Tag> {
        unsafe { Vacant::insert_one::<0>(&*self.store, value) }
    }
}

const _: () = {
    assert!(mem::size_of::<Permit<'_, u64, ()>>() == mem::size_of::<usize>());
    assert!(mem::size_of::<Option<Permit<'_, u64, ()>>>() == mem::size_of::<usize>());
    assert!(mem::size_of::<Vacant<u64, &'_ Store<u64>, ()>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Live<u64, &'_ Store<u64>, ()>>() == 2 * mem::size_of::<usize>());
};

/// A store borrow whose accounting is fixed by its exclusive topology owner.
pub struct Borrow<'a, T, const TRACK: bool>(pub(crate) &'a Store<T>);

// SAFETY: topology owners keep this fixed policy from insertion through removal.
impl<T, const TRACK: bool> linked::Sealed<T> for Borrow<'_, T, TRACK> {}

impl<T, const TRACK: bool> linked::Source<T> for Borrow<'_, T, TRACK> {
    const TRACK: bool = TRACK;

    fn store(&self) -> &Store<T> {
        self.0
    }
}

pub struct Bound<'a, T, Tag = (), const TRACK: bool = true> {
    store: &'a Store<T>,
    state: &'a mut fifo::Fifo<Tag>,
}

impl<'a, T, Tag, const TRACK: bool> Bound<'a, T, Tag, TRACK> {
    /// # Safety
    /// The state owns this store's live partition under its unchanged TRACK policy.
    pub unsafe fn new(state: &'a mut fifo::Fifo<Tag>, store: &'a Store<T>) -> Self {
        Self { store, state }
    }
}

impl<T, Tag, const TRACK: bool> linked::Sealed<T> for Bound<'_, T, Tag, TRACK> {}

impl<T, Tag, const TRACK: bool> linked::Source<T> for Bound<'_, T, Tag, TRACK> {
    const TRACK: bool = TRACK;

    fn store(&self) -> &Store<T> {
        self.store
    }
}

impl<T, Tag, const TRACK: bool> Bound<'_, T, Tag, TRACK> {
    pub fn pop_front(&mut self) -> Option<T> {
        let index = self.state.links.head()?;
        Some(unsafe { self.state.pop::<_, TRACK>(self.store, index) })
    }
}

impl<'a, T, Tag> Bound<'a, T, Tag> {
    /// # Safety
    /// `index` is the unchanged front of this bound queue.
    pub(in crate::depot) unsafe fn detach(self, index: Index<Tag>) -> Live<T, Self, Tag> {
        unsafe { self.state.unlink(self.store, index) };
        unsafe { Live::detached(self, index) }
    }

    pub fn front_entry(self) -> Option<Front<'a, T, Tag>> {
        let index = self.state.links.head()?;
        Some(Front { owner: self, index })
    }
}

impl<'a, T, Tag, const TRACK: bool> Vacant<T, Bound<'a, T, Tag, TRACK>, Tag> {
    pub fn append(self, value: T) {
        self.insert(value).publish::<false>();
    }
}

impl<T, Tag, const TRACK: bool> Live<T, Bound<'_, T, Tag, TRACK>, Tag> {
    pub fn publish<const FRONT: bool>(self) {
        let (owner, index) = unsafe { self.0.into_parts() };
        // SAFETY: the bound owner retains this detached node's queue and store.
        unsafe { owner.state.link::<_, FRONT>(owner.store, index) };
    }
}

pub struct Front<'a, T, Tag> {
    owner: Bound<'a, T, Tag>,
    index: Index<Tag>,
}

impl<T, Tag> Front<'_, T, Tag> {
    pub fn get_mut(&mut self) -> &mut T {
        // SAFETY: this entry's exclusive owner borrow is the capability for
        // the unchanged front slot; the returned borrow cannot outlive `self`.
        unsafe { &mut *self.owner.store.value_ptr(self.index) }
    }

    pub fn discard(self) {
        drop(unsafe { self.owner.detach(self.index) });
    }
}

const _: () = assert!(mem::size_of::<Front<'_, u64, ()>>() == 3 * mem::size_of::<usize>());

/// Capacity retained by one input traversal, including its recycled slots.
pub struct Reserve<T, H: linked::Source<T>, Tag = ()> {
    pub(in crate::depot::arena::linked) owner: H,
    pub(in crate::depot::arena::linked) remaining: u32,
    domain: marker::PhantomData<fn(T, Tag) -> (T, Tag)>,
}

impl<T, H: linked::Source<T>, Tag> Reserve<T, H, Tag> {
    pub(crate) fn try_new(owner: H, count: capacity::Count) -> Result<Self, capacity::Shortage> {
        owner.store().check(count)?;
        // SAFETY: this store just admitted the complete count.
        Ok(unsafe { Self::new(owner, count) })
    }

    /// # Safety
    /// This exact store currently has at least `count` available slots.
    pub(crate) unsafe fn new(owner: H, count: capacity::Count) -> Self {
        owner.store().debit(count);
        Self {
            owner,
            remaining: count.raw(),
            domain: marker::PhantomData,
        }
    }
}

impl<'a, T, Tag> Reserve<T, &'a Store<T>, Tag> {
    /// Consumes one proved outstanding reservation without repeating admission.
    pub fn claim(
        proof: depot::raw::Proof<&mut Self, linked::Available>,
        value: T,
    ) -> Live<T, &'a Store<T>, Tag> {
        let reserve = proof.into_inner();
        reserve.remaining = reserve.remaining.wrapping_sub(1);
        unsafe { Live::claim::<0>(reserve.owner, value) }
    }

    /// Returns this exact store's vacant slot to the traversal's reserved capacity.
    pub fn recycle(proof: Vacancy<'_, 'a, Self, T, Tag>) {
        let (reserve, slot) = proof.into_inner();
        // SAFETY: this proof transfers the slot back to this traversal's reserved count.
        let (store, index) = unsafe { slot.0.into_parts() };
        let index = index.raw();
        store.recycle(index, unsafe { store.slot(index) }, false);
        reserve.remaining = reserve.remaining.wrapping_add(1);
    }
}

impl<T, Tag> Reserve<T, Bound<'_, T, Tag>, Tag> {
    pub fn append(
        proof: depot::raw::Proof<&mut mem::ManuallyDrop<Self>, linked::Available>,
        value: T,
    ) {
        let owner = &mut proof.into_inner().owner;
        // SAFETY: this unchanged source item consumes the exact bound queue debit.
        unsafe { Live::claim::<0>(owner.store, value).append_to(owner.state) };
    }
}

impl<T, H: linked::Source<T>, Tag> Drop for Reserve<T, H, Tag> {
    fn drop(&mut self) {
        self.owner.store().refund(self.remaining);
    }
}

const _: () =
    assert!(mem::size_of::<Reserve<u64, &'_ Store<u64>>>() == 2 * mem::size_of::<usize>());

type Vacancy<'s, 'a, S, T, Tag> =
    depot::raw::Proof<(&'s mut S, Vacant<T, &'a Store<T>, Tag>), linked::Same>;

/// Insertion cursor with only predecessor and current positions.
pub struct Cursor<'a, T, Tag> {
    store: &'a Store<T>,
    state: &'a mut head::List<Tag>,
    previous: Index<Tag>,
    current: Index<Tag>,
}

impl<'a, T, Tag> Cursor<'a, T, Tag> {
    /// # Safety
    /// The state owns one acyclic live partition in this exact store.
    pub(in crate::depot::arena::linked) const unsafe fn new(
        store: &'a Store<T>,
        state: &'a mut head::List<Tag>,
    ) -> Self {
        Self {
            store,
            current: state.head,
            state,
            previous: Index::NONE,
        }
    }

    pub fn current(&self) -> Option<&T> {
        let current = self.current;
        if current == Index::NONE {
            return None;
        }
        Some(unsafe { self.store.value(current) })
    }

    pub fn advance(&mut self) {
        let current = self.current;
        if current.get().is_none() {
            return;
        }
        self.previous = current;
        self.current = unsafe { self.store.next(current) };
    }

    /// Publishes the initialized detached claim into its proved original node set.
    pub fn insert(proof: Member<'_, 'a, Self, T, Tag>) {
        let (cursor, claim) = proof.into_inner();
        let inserted = unsafe { claim.into_index() };
        unsafe { cursor.store.set_next(inserted, cursor.current) };
        if cursor.previous.get().is_none() {
            cursor.state.head = inserted;
        } else {
            unsafe { cursor.store.set_next(cursor.previous, inserted) };
        }
        cursor.previous = inserted;
    }
}

const _: () = assert!(mem::size_of::<Cursor<'_, u64, ()>>() == 3 * mem::size_of::<usize>());

type Member<'s, 'a, S, T, Tag> =
    depot::raw::Proof<(&'s mut S, Live<T, &'a Store<T>, Tag>), linked::Same>;

/// The unchanged list front tied to its store and owner borrows.
#[must_use]
pub struct Entry<'a, 'b, T, Tag> {
    store: &'a Store<T>,
    state: &'b mut head::List<Tag>,
}

impl<'a, 'b, T, Tag> Entry<'a, 'b, T, Tag> {
    /// # Safety
    /// The state owns a nonempty acyclic live partition in this exact store.
    pub(in crate::depot::arena::linked) const unsafe fn new(
        store: &'a Store<T>,
        state: &'b mut head::List<Tag>,
    ) -> Self {
        Self { store, state }
    }

    pub fn get(&self) -> &T {
        unsafe { self.store.value(self.state.head) }
    }

    pub fn pop(self) -> T {
        self.take().0
    }

    pub fn take(self) -> (T, Vacant<T, &'a Store<T>, Tag>) {
        let index = self.state.head;
        self.state.head = unsafe { self.store.next(index) };
        unsafe { Live::detached(self.store, index) }.take()
    }
}

const _: () = assert!(mem::size_of::<Entry<'_, '_, u64, ()>>() == 2 * mem::size_of::<usize>());

pub(crate) struct Drain<'a, T, Tag = ()> {
    store: &'a Store<T>,
    next: Index<Tag>,
}

impl<'a, T, Tag> Drain<'a, T, Tag> {
    /// # Safety
    /// Transfer the complete, disjoint, tracked partition starting at `next` in this store.
    pub(crate) unsafe fn new(store: &'a Store<T>, next: Index<Tag>) -> Self {
        Self { store, next }
    }
}

impl<'a, T, Tag> Iterator for Drain<'a, T, Tag> {
    type Item = Live<T, &'a Store<T>, Tag>;

    fn next(&mut self) -> Option<Self::Item> {
        let head = self.next;
        head.get()?;
        // SAFETY: keep the next before transferring this initialized slot and its return right.
        self.next = unsafe { self.store.next(head) };
        Some(unsafe { Live::detached(self.store, head) })
    }
}

impl<T, Tag> Drop for Drain<'_, T, Tag> {
    fn drop(&mut self) {
        for _ in self {}
    }
}

/// Compact position in one linked-slot domain.
#[repr(transparent)]
#[derive(Debug)]
pub struct Index<Tag = ()> {
    raw: u32,
    domain: marker::PhantomData<fn(Tag) -> Tag>,
}

impl<Tag> Index<Tag> {
    /// The reserved absent link: every other value preserves its domain tag.
    pub(crate) const NONE: Self = Self::new(u32::MAX);

    pub(crate) const fn new(raw: u32) -> Self {
        Self {
            raw,
            domain: marker::PhantomData,
        }
    }

    pub(crate) const fn get(self) -> Option<u32> {
        if self.raw == u32::MAX {
            None
        } else {
            Some(self.raw)
        }
    }

    pub(crate) const fn raw(self) -> u32 {
        self.raw
    }
}

impl<Tag> Clone for Index<Tag> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Tag> Copy for Index<Tag> {}

impl<Tag> PartialEq for Index<Tag> {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl<Tag> Eq for Index<Tag> {}

const _: () = {
    assert!(mem::size_of::<Index>() == mem::size_of::<u32>());
    assert!(mem::align_of::<Index>() == mem::align_of::<u32>());
};

impl<'fifo, 'pool, T> Vacant<T, &'fifo mut Fifo<'pool, T>> {
    /// Initializes and publishes this reserved node into its original FIFO.
    pub fn push_back(self, value: T) {
        let (fifo, index) = unsafe { self.insert(value).0.into_parts() };
        unsafe { fifo.links.append_end(&fifo.arena.inner, index) };
    }
}
