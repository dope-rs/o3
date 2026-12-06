use std::{mem, num, ptr, slice};

use crate::{
    buffer::{
        self,
        bytes::window::{Capacity, Snapshot},
        pool::owners,
        resident,
        resident::staging,
        storage, write,
    },
    mem::{credit, rc},
};
use storage::alloc;

pub(in crate::buffer) struct Window<P: buffer::raw::Policy, const MAX_CAPACITY: usize> {
    pub(in crate::buffer) buf: crate::mem::raw::Owner<buffer::raw::Header<P>>,
    cap: Capacity<MAX_CAPACITY>,
    head: u32,
}

impl<P: buffer::raw::Policy, const MAX_CAPACITY: usize> Window<P, MAX_CAPACITY> {
    pub(in crate::buffer) fn len(&self) -> u32 {
        self.head
    }

    pub(in crate::buffer) fn capacity(&self) -> num::NonZero<u32> {
        self.cap.nonzero()
    }

    fn append_end(&self, added: usize) -> Option<u32> {
        if added <= (self.cap.get() - self.head) as usize {
            Some(self.head + added as u32)
        } else {
            None
        }
    }
}

impl<'d> Window<resident::Budget<'d>, { u32::MAX as usize }> {
    pub(in crate::buffer) fn try_staged<I: buffer::raw::Transfer>(
        reserve: staging::Reserve<(&mut Self, &mut u32), owners::Measured<I>>,
    ) -> Result<(), alloc::Error<credit::Error>> {
        let ((state, tail), target, src) = reserve.into_parts();
        if let Some(end) = state.append_end(src.len()) {
            state.append_at(state.head, src.into_input(), end);
            return Ok(());
        }
        let required = num::NonZero::<u32>::MIN
            .saturating_add(((state.head - *tail) as usize + src.len() - 1) as u32);
        state.try_full(tail, src.into_input(), required.into(), target.into())
    }

    pub(in crate::buffer) fn from_staged<I: buffer::raw::Transfer>(
        reserve: staging::Reserve<resident::Budget<'d>, (&[u8], owners::Measured<I>)>,
    ) -> Result<Self, alloc::Error<credit::Error>> {
        let (budget, target, (first, second)) = reserve.into_parts();
        let capacity = Capacity::from(target);
        let len = (first.len() + second.len()) as u32;
        Self::try_allocate(
            budget,
            capacity,
            capacity,
            (first, second.into_input()),
            len,
        )
    }
}

const _: () = assert!(size_of::<Window<(), 1>>() == 2 * size_of::<usize>());

#[derive(Clone, Copy)]
#[repr(C)]
struct Growth<const MAX: usize> {
    capacity: Capacity<MAX>,
    amount: num::NonZero<u32>,
}

impl<const MAX: usize> Growth<MAX> {
    fn new(current: Capacity<MAX>, target: Capacity<MAX>) -> Option<Self> {
        let amount = num::NonZero::new(target.get().saturating_sub(current.get()))?;
        Some(Self {
            capacity: target,
            amount,
        })
    }
    fn apply<P: buffer::raw::Policy, I: buffer::raw::Transfer>(
        self,
        state: &mut Window<P, MAX>,
        tail: &mut u32,
        ideal: Self,
        end: u32,
        src: I,
    ) -> Result<(), alloc::Error<P::Failure>> {
        let Some(heap) = buffer::raw::Heap::try_borrow(&mut state.buf) else {
            return state.fresh(tail, ideal.capacity, self.capacity, src, end);
        };
        let mut growth = if ideal.amount.get() as usize <= heap.seed().available() {
            ideal
        } else {
            self
        };
        loop {
            // SAFETY: both growth choices carry the exact delta for this exclusive
            // allocation and admit the initialized suffix followed by src.
            match unsafe {
                heap.try_grow(
                    growth.capacity.nonzero(),
                    growth.amount,
                    *tail..state.head,
                    &src,
                )
            } {
                Ok(()) => {
                    state.cap = growth.capacity;
                    state.head = end;
                    *tail = 0;
                    return Ok(());
                }
                Err(alloc::Error::Allocation(_)) if growth.capacity != self.capacity => {
                    growth = self
                }
                Err(error) => return Err(error),
            }
        }
    }
}

const _: () = {
    assert!(size_of::<Growth<1>>() == size_of::<u64>());
    assert!(size_of::<Option<Growth<1>>>() == size_of::<Growth<1>>());
};

impl<P: buffer::raw::Policy, const MAX_CAPACITY: usize> Window<P, MAX_CAPACITY> {
    fn append_at<I: buffer::raw::Transfer>(&mut self, start: u32, src: I, end: u32) {
        let target = buffer::raw::Header::data(self.buf.as_ptr()).as_ptr();
        // SAFETY: the owner admitted this disjoint source for the suffix at start.
        unsafe { src.copy_to(target.add(start as usize)) };
        self.head = end;
    }

    fn try_full<I: buffer::raw::Transfer>(
        &mut self,
        tail: &mut u32,
        src: I,
        required: Capacity<MAX_CAPACITY>,
        ideal: Capacity<MAX_CAPACITY>,
    ) -> Result<(), alloc::Error<P::Failure>> {
        let Some(growth) = Growth::new(self.cap, required) else {
            let Some(heap) = buffer::raw::Heap::try_borrow(&mut self.buf) else {
                return self.fresh(tail, self.cap, required, src, required.get());
            };
            let start = *tail;
            let len = self.head - start;
            if start != 0 && len != 0 {
                let pointer = heap.as_mut_ptr().cast::<u8>();
                // SAFETY: this is the sole owner of the initialized suffix.
                unsafe { ptr::copy(pointer.add(start as usize), pointer, len as usize) };
            }
            self.append_at(len, src, required.get());
            *tail = 0;
            return Ok(());
        };
        let ideal = Growth::new(self.cap, ideal).unwrap_or(growth);
        growth.apply(self, tail, ideal, required.get(), src)
    }

    fn fresh<I: buffer::raw::Transfer>(
        &mut self,
        tail: &mut u32,
        ideal: Capacity<MAX_CAPACITY>,
        required: Capacity<MAX_CAPACITY>,
        src: I,
        len: u32,
    ) -> Result<(), alloc::Error<P::Failure>> {
        // SAFETY: the owner's cursor lies within this unchanged initialized prefix.
        let first = unsafe { buffer::raw::Prefix::as_slice(self).get_unchecked(*tail as usize..) };
        *self = Self::try_allocate(self.buf.get().seed(), ideal, required, (first, src), len)?;
        *tail = 0;
        Ok(())
    }
}

impl<'d> Window<resident::Budget<'d>, { u32::MAX as usize }> {
    /// Consumes strict growth bound to this unchanged exclusive state.
    pub(in crate::buffer) fn try_reserve(
        reserve: staging::Reserve<(&mut Self, &mut u32), ()>,
    ) -> Result<(), alloc::Error<credit::Error>> {
        let ((state, tail), target, ()) = reserve.into_parts();
        let growth = Growth {
            capacity: target.into(),
            amount: num::NonZero::<u32>::MIN.saturating_add(target.get() - state.cap.get() - 1),
        };
        let len = state.head - *tail;
        growth.apply(state, tail, growth, len, &[][..])
    }
}

impl<P: buffer::raw::Policy, const MAX_CAPACITY: usize> Window<P, MAX_CAPACITY> {
    fn try_allocate<I: buffer::raw::Transfer>(
        seed: P,
        ideal: Capacity<MAX_CAPACITY>,
        need: Capacity<MAX_CAPACITY>,
        sources: I,
        len: u32,
    ) -> Result<Self, alloc::Error<P::Failure>> {
        let target = if ideal.get() as usize <= P::available(seed) {
            ideal
        } else {
            need
        };
        let (mut heap, cap) = match buffer::raw::Heap::try_new(seed, target.nonzero()) {
            Ok(heap) => (heap, target),
            Err(alloc::Error::Allocation(crate::alloc::Exhausted)) if target != need => {
                (buffer::raw::Heap::try_new(seed, need.nonzero())?, need)
            }
            Err(error) => return Err(error),
        };
        // SAFETY: the admitted sources fit this fresh allocation, which remains
        // exclusively owned until the complete initialized prefix is published.
        unsafe { sources.copy_to(heap.as_mut_ptr().cast()) };
        Ok(Self {
            buf: heap.into_shared(),
            cap,
            head: len,
        })
    }
}

// SAFETY: Window retains the allocation and its exact initialized prefix;
// shared snapshots cannot mutate that prefix while this state is borrowed.
unsafe impl<P: buffer::raw::Policy, const MAX: usize> buffer::raw::Prefix for Window<P, MAX> {
    fn prefix(&self) -> (*mut mem::MaybeUninit<u8>, u32) {
        (
            buffer::raw::Header::data(self.buf.as_ptr()).as_ptr().cast(),
            self.head,
        )
    }
}

impl<const MAX: usize> Window<(), MAX> {
    /// Borrows the physical unpublished suffix without allocating or reclaiming bytes.
    pub(in crate::buffer) fn spare(snapshot: &mut Snapshot<MAX>) -> write::raw::Spare<'_> {
        let Some(state) = &mut snapshot.state else {
            // SAFETY: an absent allocation has no initialized or writable bytes.
            return unsafe { write::raw::Spare::from_parts(&mut [], &mut snapshot.tail) };
        };
        let pointer = buffer::raw::Header::data(state.buf.as_ptr())
            .as_ptr()
            .cast::<mem::MaybeUninit<u8>>();
        let start = state.head as usize;
        let len = (state.cap.get() - state.head) as usize;
        // SAFETY: head excludes every published range and this loan owns the unpublished suffix.
        let spare = unsafe { slice::from_raw_parts_mut(pointer.add(start), len) };
        // SAFETY: the same allocation owns the suffix and its unchanged initialization word.
        unsafe { write::raw::Spare::from_parts(spare, &mut state.head) }
    }

    /// Transfers the initialized suffix, retaining its allocation even when empty.
    pub(in crate::buffer) fn freeze(snapshot: Snapshot<MAX>) -> storage::Shared {
        let Some(state) = snapshot.state else {
            return storage::Shared::new();
        };
        let len = state.head - snapshot.tail;
        // SAFETY: Snapshot transfers its exact initialized suffix and owning edge;
        // a zero-length suffix at the initialized end is a valid owned extent.
        storage::Shared::from(unsafe {
            buffer::raw::Header::into_range(state.buf, snapshot.tail, len)
        })
    }

    pub(in crate::buffer) fn retain(
        view: buffer::View<'_, Snapshot<MAX>>,
    ) -> Result<Option<storage::Shared>, rc::Error> {
        use buffer::raw::Retain as _;
        let Some(state) = &view.source.state else {
            return Ok(None);
        };
        if view.is_empty() {
            return Ok(None);
        }
        let edge = state.buf.try_retain()?;
        // SAFETY: this view holds the selected initialized range in the same retained allocation.
        Ok(Some(storage::Shared::from(unsafe {
            storage::raw::Extent::from_bytes(view.as_slice()).bind(edge)
        })))
    }

    /// Copies the input into one allocation, growing from the initial capacity as needed.
    pub(in crate::buffer) fn try_copy(
        src: &[u8],
        capacity: num::NonZero<usize>,
    ) -> Result<Snapshot<MAX>, storage::AllocError> {
        let initial = Capacity::try_new(capacity).map_err(storage::AllocError::Capacity)?;
        let need = if src.len() > initial.get() as usize {
            let capacity = num::NonZero::<usize>::MIN.saturating_add(src.len() - 1);
            Capacity::try_new(capacity).map_err(storage::AllocError::Capacity)?
        } else {
            initial
        };
        let state = Window::try_allocate((), initial.grow(need), need, src, src.len() as u32)
            .map_err(alloc::Error::into_alloc)
            .map_err(storage::AllocError::Exhausted)?;
        Ok(Snapshot {
            state: Some(state),
            tail: 0,
        })
    }

    /// Mutably borrows the visible suffix, copying only when another owner shares it.
    pub(in crate::buffer) fn try_as_mut(
        snapshot: &mut Snapshot<MAX>,
    ) -> Result<&mut [u8], storage::AllocError> {
        let Some(state) = &mut snapshot.state else {
            return Ok(&mut []);
        };
        let tail = &mut snapshot.tail;
        let len = state.head - *tail;
        if len == 0 {
            return Ok(&mut []);
        }
        if !crate::mem::raw::Edge::is_unique(state.buf.get()) {
            state
                .fresh(tail, state.cap, state.cap, &[][..], len)
                .map_err(alloc::Error::into_alloc)
                .map_err(storage::AllocError::Exhausted)?;
        }
        // SAFETY: uniqueness admission or fresh replacement retains this exact
        // initialized suffix exclusively for the original mutable owner loan.
        Ok(unsafe {
            buffer::raw::range_mut(
                buffer::raw::Header::data(state.buf.as_ptr()).as_ptr(),
                *tail as usize,
                len as usize,
            )
        })
    }

    pub(in crate::buffer) fn write<const N: usize>(
        snapshot: &mut Snapshot<MAX>,
        slices: [&[u8]; N],
    ) -> Result<(), storage::AllocError> {
        if let &[bytes] = slices.as_slice() {
            if bytes.is_empty() {
                return Ok(());
            }
            if let Some(state) = &mut snapshot.state
                && let Some(end) = state.append_end(bytes.len())
            {
                state.append_at(state.head, bytes, end);
                return Ok(());
            }
            let required = Capacity::try_append(snapshot, bytes.len(), &[])
                .map_err(storage::AllocError::Capacity)?;
            return try_store::<false, _, MAX>(snapshot, bytes, required);
        }
        let required =
            Capacity::try_append(snapshot, 0, &slices).map_err(storage::AllocError::Capacity)?;
        try_store::<true, _, MAX>(snapshot, &slices, required)
    }
}

fn try_store<const CHECK_SPARE: bool, I: buffer::raw::Transfer, const MAX: usize>(
    snapshot: &mut Snapshot<MAX>,
    src: I,
    required: Option<Capacity<MAX>>,
) -> Result<(), storage::AllocError> {
    let Some(required) = required else {
        return Ok(());
    };
    match &mut snapshot.state {
        Some(state) => {
            if CHECK_SPARE && required.get() <= state.cap.get() - snapshot.tail {
                state.append_at(state.head, src, snapshot.tail + required.get());
                return Ok(());
            }
            state.try_full(&mut snapshot.tail, src, required, state.cap.grow(required))
        }
        slot @ None => Window::try_allocate((), required, required, src, required.get())
            .map(|state| *slot = Some(state)),
    }
    .map_err(alloc::Error::into_alloc)
    .map_err(storage::AllocError::Exhausted)
}

// SAFETY: snapshots hold the physical allocation and their consumed offset never exceeds its initialized end.
unsafe impl<const MAX: usize> buffer::raw::Prefix for Snapshot<MAX> {
    fn prefix(&self) -> (*mut mem::MaybeUninit<u8>, u32) {
        match &self.state {
            Some(state) => buffer::raw::Prefix::prefix(state),
            None => (ptr::NonNull::dangling().as_ptr(), 0),
        }
    }

    fn start(&self) -> u32 {
        self.tail
    }
}
