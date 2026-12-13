use std::{cell::Cell, marker::PhantomData, mem, pin::Pin, ptr::NonNull};

use crate::{
    base::marker::ThreadBound,
    depot,
    mem::quota::{Admission, Ledger},
};

#[derive(Clone, Copy)]
struct Active<W> {
    target: NonNull<u8>,
    value: W,
}

type State<W> = Cell<Option<Active<W>>>;
type Entry<W> = depot::raw::Entry<State<W>>;

/// A bounded FIFO of pinned registrations.
#[repr(align(2))]
pub struct Fifo<W: Copy> {
    links: depot::raw::Links<State<W>>,
    len: Cell<usize>,
    capacity: usize,
}

/// A single registration with no waiting list.
#[repr(align(2))]
pub struct Slot<W: Copy> {
    entry: Cell<Option<NonNull<Entry<W>>>>,
}

/// The pinned owner unlinks itself before its storage is released.
#[repr(C)]
pub struct Waiter<'q, W: Copy> {
    entry: Entry<W>,
    target: PhantomData<Cell<&'q ()>>,
    thread: ThreadBound,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Change<W> {
    Fresh,
    /// Already registered here. The original value and position are unchanged.
    Present(W),
    /// Moved from a different endpoint, returning its former value.
    Moved(W),
}

struct Vacant<'a, 'q, W: Copy, R>(Pin<&'a Waiter<'q, W>>, R);
struct Empty;

trait Target<W: Copy>: Sized {
    const TAG: usize;
    type Room;

    fn room(&self) -> Option<Self::Room>;
    fn attach<'q>(&'q self, node: Vacant<'_, 'q, W, Self::Room>);
    fn front(&self) -> Option<Pin<&Entry<W>>>;

    /// # Safety
    /// This endpoint owns the pinned entry until this call unlinks it.
    unsafe fn detach<const FRONT: bool>(&self, entry: Pin<&Entry<W>>);

    fn address(&self) -> NonNull<u8> {
        NonNull::from(self).cast().map_addr(|addr| addr | Self::TAG)
    }

    unsafe fn take_front(&self, entry: Pin<&Entry<W>>) -> W {
        unsafe { self.detach::<true>(entry) };
        let Some(active) = entry.value().take() else {
            unreachable!("entry")
        };
        active.value
    }
}

pub trait Sealed<W> {}
impl<W: Copy, T: Target<W>> Sealed<W> for T {}

pub trait Endpoint<W: Copy>: Sealed<W> {
    fn try_register<'q>(&'q self, node: Pin<&Waiter<'q, W>>, value: W) -> Result<Change<W>, W>;
    fn try_pop<Tag>(&self, credit: &Ledger<Tag>) -> Admission<W>;
    fn pop(&self) -> Option<W>;
}

impl<W: Copy, T: Target<W>> Endpoint<W> for T {
    fn try_register<'q>(&'q self, node: Pin<&Waiter<'q, W>>, value: W) -> Result<Change<W>, W> {
        let target = self.address();
        let state = node.entry.value();
        let prior = state.get();
        if let Some(active) = prior
            && active.target == target
        {
            return Ok(Change::Present(active.value));
        }
        let room = self.room().ok_or(value)?;
        let change = match prior {
            Some(active) => {
                // SAFETY: the old target still owns this exact pinned node.
                unsafe { active.unlink(node.entry()) };
                Change::Moved(active.value)
            }
            None => Change::Fresh,
        };
        state.set(Some(Active { target, value }));
        self.attach(Vacant(node, room));
        Ok(change)
    }

    fn try_pop<Tag>(&self, credit: &Ledger<Tag>) -> Admission<W> {
        let Some(entry) = self.front() else {
            return Admission::Empty;
        };
        if credit.take().is_err() {
            return Admission::Exhausted;
        }
        // SAFETY: no user code runs between observing this head and unlinking it.
        Admission::Item(unsafe { self.take_front(entry) })
    }

    fn pop(&self) -> Option<W> {
        let entry = self.front()?;
        Some(unsafe { self.take_front(entry) })
    }
}

impl<W: Copy> Active<W> {
    /// # Safety
    /// This is the active target of this very entry, still held for 'q.
    unsafe fn unlink(self, entry: Pin<&Entry<W>>) {
        // SAFETY: both endpoints are aligned to two. Only Slot sets bit zero.
        if self.target.addr().get() & 1 == 0 {
            let fifo = self.target.cast::<Fifo<W>>();
            unsafe { fifo.as_ref().detach::<false>(entry) };
        } else {
            let slot = self.target.as_ptr().wrapping_sub(1).cast::<Slot<W>>();
            unsafe { (*slot).detach::<false>(entry) };
        }
    }
}

impl<W: Copy> Target<W> for Fifo<W> {
    const TAG: usize = 0;
    type Room = usize;

    fn room(&self) -> Option<usize> {
        let len = self.len();
        (len < self.capacity).then_some(len)
    }

    fn attach<'q>(&'q self, node: Vacant<'_, 'q, W, usize>) {
        // SAFETY: this detached owner is pinned and will unlink itself on drop.
        unsafe { self.links.push_back(node.0.entry()) };
        self.len.set(node.1 + 1);
    }

    fn front(&self) -> Option<Pin<&Entry<W>>> {
        self.links.front()
    }

    unsafe fn detach<const FRONT: bool>(&self, entry: Pin<&Entry<W>>) {
        unsafe { self.links.remove::<FRONT>(entry) };
        self.len.set(self.len() - 1);
    }
}

impl<W: Copy> Fifo<W> {
    pub const fn new(capacity: usize) -> Self {
        Self {
            links: depot::raw::Links::new(),
            len: Cell::new(0),
            capacity,
        }
    }

    pub fn len(&self) -> usize {
        self.len.get()
    }

    pub fn is_empty(&self) -> bool {
        self.links.is_empty()
    }

    pub fn contains(&self, node: &Waiter<'_, W>) -> bool {
        node.entry
            .value()
            .get()
            .is_some_and(|active| active.target == self.address())
    }
}

impl<W: Copy> Target<W> for Slot<W> {
    const TAG: usize = 1;
    type Room = Empty;

    fn room(&self) -> Option<Empty> {
        self.is_empty().then_some(Empty)
    }

    fn attach<'q>(&'q self, node: Vacant<'_, 'q, W, Empty>) {
        self.entry.set(Some(NonNull::from(&node.0.entry)));
    }

    fn front(&self) -> Option<Pin<&Entry<W>>> {
        // SAFETY: the slot retains only a live, pinned waiter until removal.
        Some(unsafe { Pin::new_unchecked(self.entry.get()?.as_ref()) })
    }

    unsafe fn detach<const FRONT: bool>(&self, _: Pin<&Entry<W>>) {
        self.entry.set(None);
    }
}

impl<W: Copy> Default for Slot<W> {
    fn default() -> Self {
        Self::new()
    }
}

impl<W: Copy> Slot<W> {
    pub const fn new() -> Self {
        Self {
            entry: Cell::new(None),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entry.get().is_none()
    }
}

impl<W: Copy> Default for Waiter<'_, W> {
    fn default() -> Self {
        Self::new()
    }
}

impl<W: Copy> Waiter<'_, W> {
    pub const fn new() -> Self {
        Self {
            entry: Entry::new(Cell::new(None)),
            target: PhantomData,
            thread: ThreadBound::NEW,
        }
    }

    pub fn current(&self) -> Option<W> {
        self.entry.value().get().map(|active| active.value)
    }

    fn entry(self: Pin<&Self>) -> Pin<&Entry<W>> {
        // SAFETY: the private entry is structurally pinned until Drop unlinks it.
        unsafe { Pin::new_unchecked(&self.get_ref().entry) }
    }

    pub fn rearm(self: Pin<&Self>, value: W) -> Option<W> {
        let state = self.entry.value();
        let active = state.get()?;
        state.set(Some(Active { value, ..active }));
        Some(active.value)
    }

    pub fn unregister(self: Pin<&Self>) {
        if let Some(active) = self.entry.value().take() {
            // SAFETY: taking the active state grants this node's sole removal.
            unsafe { active.unlink(self.entry()) };
        }
    }
}

impl<W: Copy> Drop for Waiter<'_, W> {
    fn drop(&mut self) {
        // SAFETY: the waiter remains at its final address through destruction.
        unsafe { Pin::new_unchecked(&*self) }.unregister();
    }
}

const _: () = {
    type Wake = [usize; 2];
    assert!(mem::size_of::<Fifo<Wake>>() == 4 * mem::size_of::<usize>());
    assert!(mem::size_of::<Slot<Wake>>() == mem::size_of::<usize>());
    assert!(mem::size_of::<Waiter<'_, Wake>>() == 5 * mem::size_of::<usize>());
};
