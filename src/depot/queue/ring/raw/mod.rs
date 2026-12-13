use std::{marker::PhantomData, mem, ptr};

use crate::{
    depot::{capacity, queue::ring},
    mem::slot,
};

mod plane;
mod state;
mod window;

pub use plane::Plane;
pub(crate) use state::State;
pub use window::Window;

pub trait Access {
    type Entry;
    type Permit<Op>;
}

#[must_use]
pub struct Peek<'a, A: Access, T>(&'a mut Plane<A>, PhantomData<fn(T) -> T>);

#[must_use]
pub struct Reservation<'a, A: Access, T, const N: usize>(&'a mut Plane<A>, PhantomData<fn(T) -> T>);

impl<'a, A: Access, T> Peek<'a, A, T> {
    pub fn read(&self) -> T {
        unsafe { self.0.base.add(self.0.start()).cast::<T>().read() }
    }

    pub fn advance(self) -> &'a mut Plane<A> {
        self.0.position = self.0.position.wrapping_add(1);
        self.0
    }
}

impl<A: Access> Reservation<'_, A, A::Entry, 1> {
    pub fn get_mut(&mut self) -> &mut A::Entry {
        unsafe { self.0.base.add(self.0.start()).as_mut() }
    }

    pub fn advance(self) {
        self.0.position = self.0.position.wrapping_add(1);
    }
}

impl<A: Access, T, const N: usize> Reservation<'_, A, T, N> {
    pub fn push(self, source: &[T; N]) {
        let n = capacity::Limit::<N>::fixed::<N>().count().get();
        let start = self.0.start();
        let [first, rest] = if N == 1 {
            [1, 0]
        } else {
            runs(start, self.0.mask as usize + 1, N).1
        };
        let base = self.0.base.cast::<T>();
        unsafe {
            base.add(start)
                .as_ptr()
                .copy_from_nonoverlapping(source.as_ptr(), first);
            if rest != 0 {
                base.as_ptr()
                    .copy_from_nonoverlapping(source.as_ptr().add(first), rest);
            }
        }
        self.0.position = self.0.position.wrapping_add(n);
    }
}

pub(crate) fn runs(start: usize, capacity: usize, len: usize) -> (usize, [usize; 2]) {
    let first = len.min(capacity - start);
    (start, [first, len - first])
}

/// One initialized front of its exclusively borrowed FIFO.
#[must_use]
pub struct Front<'a, T>(pub(in crate::depot::queue::ring) &'a mut ring::Fifo<T>);

/// One vacant slot of its exclusively borrowed FIFO.
#[must_use]
pub struct Vacant<'a, T>(pub(in crate::depot::queue::ring) &'a mut ring::Fifo<T>);

pub struct Scan<'a, T> {
    queue: &'a mut ring::Fifo<T>,
    unread: State<u32>,
    kept: State<u32>,
}

pub struct Entry<'a, 'q, T>(&'a mut Scan<'q, T>);

impl<'a, T> Scan<'a, T> {
    /// Visits the original FIFO once. Stopping early leaves unvisited entries before kept entries.
    pub fn new(queue: &'a mut ring::Fifo<T>) -> Self {
        Self {
            unread: mem::replace(&mut queue.state, State::EMPTY),
            queue,
            kept: State::EMPTY,
        }
    }

    pub fn front(&mut self) -> Option<Entry<'_, 'a, T>> {
        if self.unread.is_empty() {
            return None;
        }
        Some(Entry(self))
    }
}

impl<'a, T> Front<'a, T> {
    /// # Safety
    /// The exclusively borrowed FIFO contains at least one value.
    pub unsafe fn new(queue: &'a mut ring::Fifo<T>) -> Self {
        Self(queue)
    }
}

pub struct Batch<'a, T, const N: usize> {
    queue: &'a mut ring::Fifo<T>,
    left: u32,
}

impl<'a, T, const N: usize> Batch<'a, T, N> {
    pub fn try_new(
        queue: &'a mut ring::Fifo<T>,
        limit: capacity::Limit<N>,
    ) -> Result<Self, ring::Full> {
        let capacity = *queue.storage.extent();
        if capacity.get() - queue.len() < limit.get() {
            return Err(ring::Full { capacity });
        }
        Ok(Self {
            queue,
            left: limit.count().get(),
        })
    }

    pub fn vacant(&mut self) -> Option<Vacant<'_, T>> {
        self.left = self.left.checked_sub(1)?;
        Some(Vacant(self.queue))
    }
}

impl<'a, T> Entry<'a, '_, T> {
    pub fn get_mut(&mut self) -> &mut T {
        // SAFETY: this entry holds the scan's exclusive initialized front.
        unsafe { &mut *at(&self.0.queue.storage, self.0.unread.head()) }
    }

    pub fn keep(self) {
        let scan = self.0;
        // SAFETY: the unread front follows the compacted prefix and all holes belong to this scan.
        unsafe { scan.unread.transfer(&mut scan.kept, &scan.queue.storage) }
    }

    pub fn detach(self) -> slot::Occupied<'a, T> {
        let scan = self.0;
        unsafe { unlink(&scan.queue.storage, &mut scan.unread) }
    }
}

impl<'a, T> Front<'a, T> {
    pub fn get(&self) -> &T {
        let queue = &*self.0;
        // SAFETY: the exclusive front keeps this exact slot initialized.
        unsafe { &*at(&queue.storage, queue.state.head()) }
    }

    pub fn get_mut(&mut self) -> &mut T {
        let queue = &mut *self.0;
        // SAFETY: the exclusive front owns this initialized slot.
        unsafe { &mut *at(&queue.storage, queue.state.head()) }
    }

    pub fn remove(self) -> T {
        self.detach().into_inner()
    }

    pub fn take(self) -> (T, Vacant<'a, T>) {
        let queue = self.0;
        let value = Front(queue).remove();
        (value, Vacant(queue))
    }

    pub(in crate::depot::queue) fn rotate(self) -> Self {
        let (item, vacant) = Front(self.0).take();
        vacant.push_back(item);
        self
    }

    pub fn discard(self) {
        drop(self.detach());
    }

    pub fn detach(self) -> slot::Occupied<'a, T> {
        let queue = self.0;
        unsafe { unlink(&queue.storage, &mut queue.state) }
    }
}

impl<T> Vacant<'_, T> {
    pub fn push_front(self, value: T) {
        state::Space(&self.0.storage, &mut self.0.state).write::<true>(value);
    }

    pub fn push_back(self, value: T) {
        state::Space(&self.0.storage, &mut self.0.state).write::<false>(value);
    }
}

impl<T> Drop for Scan<'_, T> {
    fn drop(&mut self) {
        if self.unread.is_empty() && !self.kept.is_empty() {
            self.queue.state = self.kept;
            return;
        }
        while !self.kept.is_empty() {
            // SAFETY: the suffix ends at the original tail. Appending advances into
            // spare slots or slots already surrendered by the retained prefix.
            unsafe { self.kept.transfer(&mut self.unread, &self.queue.storage) }
        }
        self.queue.state = self.unread;
    }
}

fn at<T, S>(storage: &ring::Storage<T, S>, index: usize) -> *mut T {
    storage.as_ptr().cast_mut().wrapping_add(index).cast()
}

// SAFETY: the matching state admits a nonempty front with no outstanding slot loans.
unsafe fn unlink<'a, T, S>(
    storage: &'a ring::Storage<T, S>,
    state: &'a mut State<u32>,
) -> slot::Occupied<'a, T> {
    let index = state.pop_front(*storage.extent());
    unsafe { slot::raw::Guard::occupied(at(storage, index)) }
}

fn spans<T, S>(storage: &ring::Storage<T, S>, state: State<u32>) -> [*mut [T]; 2] {
    let (start, [front, back]) = runs(state.head(), storage.extent().get(), state.len());
    [
        ptr::slice_from_raw_parts_mut(at(storage, start), front),
        ptr::slice_from_raw_parts_mut(at(storage, 0), back),
    ]
}

// SAFETY: the exclusive owner surrenders exactly these initialized runs.
pub(super) fn retire<T, S>(storage: &mut ring::Storage<T, S>, state: State<u32>) {
    if mem::needs_drop::<T>() {
        let [front, back] = spans(storage, state);
        unsafe {
            ptr::drop_in_place(front);
            ptr::drop_in_place(back);
        }
    }
}

/// # Safety
/// `index` is in this FIFO's initialized logical range for the shared borrow.
pub(crate) unsafe fn get<T>(queue: &ring::Fifo<T>, index: usize) -> &T {
    let position = queue.state.position(queue.capacity(), index);
    unsafe { &*at(&queue.storage, position) }
}

pub(super) fn edge<const LAST: bool, T>(
    storage: &ring::Storage<T, impl Copy>,
    state: State<u32>,
) -> Option<&T> {
    let last = state.len().checked_sub(1)?;
    let index = if LAST {
        state.position(storage.extent().get(), last)
    } else {
        state.head()
    };
    Some(unsafe { &*at(storage, index) })
}

pub(super) fn slices<T>(storage: &ring::Storage<T, impl Copy>, state: State<u32>) -> (&[T], &[T]) {
    let [front, back] = spans(storage, state);
    // SAFETY: the FIFO retains both initialized runs for the shared loan.
    unsafe { (&*front, &*back) }
}

pub(super) fn slices_mut<T>(queue: &mut ring::Fifo<T>) -> (&mut [T], &mut [T]) {
    let [front, back] = spans(&queue.storage, queue.state);
    // SAFETY: this exclusive loan owns both disjoint initialized runs.
    unsafe { (&mut *front, &mut *back) }
}

pub(super) fn take<T>(pool: &ring::Pool<T>) -> Option<T> {
    let mut state = pool.state.get();
    if state.is_empty() {
        return None;
    }
    let value = unsafe { unlink(&pool.storage, &mut state) }.into_inner();
    pool.state.set(state);
    Some(value)
}

pub(super) fn publish<T>(permit: ring::Permit<'_, T>, value: T) {
    let pool = permit.pool;
    let mut state = pool.state.get();
    state::Space(&pool.storage, &mut state).write::<false>(value);
    pool.state.set(state);
    mem::forget(permit);
}

#[must_use]
pub struct Growth<'a, T> {
    ring: &'a mut Window<T>,
    spare: Option<ring::Storage<T>>,
}

#[must_use]
pub struct Tail<'a, T>(&'a mut Window<T>);

#[must_use]
pub struct Pending<'a, T> {
    slot: slot::Occupied<'a, T>,
    len: &'a mut u32,
}

impl<'a, T> Growth<'a, T> {
    pub fn commit(self) -> Tail<'a, T> {
        let ring = self.ring;
        if let Some(spare) = self.spare {
            let (head, [first, second]) = runs(ring.state.head(), ring.capacity(), ring.len());
            unsafe {
                ring.storage
                    .relocate(spare, [(head, 0, first), (0, first, second)]);
            }
            ring.state.head = 0;
        }
        unsafe { ring.vacant() }
    }
}

impl<'a, T> Tail<'a, T> {
    pub fn insert(self, value: T) -> Pending<'a, T> {
        let ring = self.0;
        let index = ring.state.position(ring.capacity(), ring.len());
        let slot = unsafe { slot::raw::Guard::vacant(at(&ring.storage, index)) };
        Pending {
            slot: slot.insert(value),
            len: &mut ring.state.len,
        }
    }
}

impl<T> Pending<'_, T> {
    pub fn get_mut(&mut self) -> &mut T {
        self.slot.get_mut()
    }

    pub fn publish(self) {
        self.slot.detach();
        *self.len += 1;
    }
}

pub struct Sweep<'a, T, const REVERSE: bool> {
    ring: &'a mut Window<T>,
    original: State<u32>,
    step: usize,
    edge: usize,
    holes: usize,
}

pub struct Item<'s, 'a, T, const REVERSE: bool> {
    scan: &'s mut Sweep<'a, T, REVERSE>,
    ptr: *mut T,
}

impl<'a, T, const REVERSE: bool> Sweep<'a, T, REVERSE> {
    pub fn entry(&mut self) -> Option<Item<'_, 'a, T, REVERSE>> {
        if self.step == self.original.len() {
            return None;
        }
        let ptr = self.slot(self.step);
        Some(Item { scan: self, ptr })
    }

    fn slot(&self, step: usize) -> *mut T {
        let offset = if REVERSE {
            self.original.len() - 1 - step
        } else {
            step
        };
        let index = self.original.position(self.ring.capacity(), offset);
        at(&self.ring.storage, index)
    }

    fn transfer(&self, ptr: *mut T, step: usize) {
        unsafe { ptr.copy_to_nonoverlapping(self.slot(step), 1) };
    }

    pub fn finish(self) -> usize {
        self.edge + self.holes
    }
}

impl<'s, T, const REVERSE: bool> Item<'s, '_, T, REVERSE> {
    pub fn get_mut(&mut self) -> &mut T {
        unsafe { &mut *self.ptr }
    }

    pub fn keep(self) {
        let scan = self.scan;
        if scan.holes != 0 {
            scan.transfer(self.ptr, scan.step - scan.holes);
        }
        scan.step += 1;
    }

    pub fn detach(self) -> slot::Occupied<'s, T> {
        let scan = self.scan;
        if scan.step == scan.edge {
            scan.edge += 1;
        } else {
            scan.holes += 1;
        }
        scan.step += 1;
        unsafe { slot::raw::Guard::occupied(self.ptr) }
    }
}

impl<T, const REVERSE: bool> Drop for Sweep<'_, T, REVERSE> {
    fn drop(&mut self) {
        let len = self.original.len();
        let removed = self.edge + self.holes;
        if removed == len {
            return;
        }
        let kept = self.step - removed;
        let shift = kept < len - self.step;
        if self.holes != 0 {
            if shift {
                for step in (self.edge..self.edge + kept).rev() {
                    self.transfer(self.slot(step), step + self.holes);
                }
            } else {
                for step in self.step..len {
                    self.transfer(self.slot(step), step - self.holes);
                }
            }
        }
        let advance = match (REVERSE, shift) {
            (true, true) => 0,
            (true, false) => self.holes,
            (false, true) => removed,
            (false, false) => self.edge,
        };
        self.ring.state = State {
            head: self.original.position(self.ring.capacity(), advance) as u32,
            len: (len - removed) as u32,
        };
    }
}

const _: () = {
    assert!(size_of::<Window<u64>>() == 3 * size_of::<usize>());
    assert!(size_of::<Growth<'_, u64>>() == 3 * size_of::<usize>());
};
