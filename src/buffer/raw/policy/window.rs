use std::{mem, num, ptr, slice};

use crate::{
    buffer::{
        self,
        bytes::window::{Capacity, Snapshot},
        pool::owners,
        resident,
        resident::staging,
        storage,
        storage::sealed,
        write,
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

    fn end(&self, added: usize) -> Option<usize> {
        if added > (self.cap.get() - self.head) as usize {
            return None;
        }
        Some(self.head as usize + added)
    }
}

impl<'d> Window<resident::Budget<'d>, { u32::MAX as usize }> {
    pub(in crate::buffer) fn try_staged<P, I: owners::Known>(
        &mut self,
        tail: &mut u32,
        required: num::NonZero<u32>,
        src: I,
        pool: &staging::Pool<'d, P>,
    ) -> Result<(), alloc::Error<credit::Error>> {
        let end = match self.end(src.len()) {
            Some(end) => end,
            None => {
                let target = pool.growth::<true>(required, self.cap.get());
                self.try_full(tail, required.into(), target.into())?;
                required.get() as usize
            }
        };
        self.append_at(end, src);
        Ok(())
    }

    pub(in crate::buffer) fn from_staged<I: owners::Known>(
        reserve: staging::Reserve<resident::Budget<'d>, (&[u8], I)>,
    ) -> Result<Self, alloc::Error<credit::Error>> {
        let (budget, target, (first, second)) = reserve.into_parts();
        let capacity = Capacity::from(target);
        let mut state = Self::try_allocate(budget, capacity, capacity, first)?;
        state.append_at(first.len() + second.len(), second);
        Ok(state)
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
    fn apply<P: buffer::raw::Policy>(
        self,
        state: &mut Window<P, MAX>,
        tail: &mut u32,
        ideal: Self,
    ) -> Result<(), alloc::Error<P::Failure>> {
        let Some(heap) = buffer::raw::Heap::try_borrow(&mut state.buf) else {
            return state.fresh(tail, ideal.capacity, self.capacity);
        };
        let mut growth = if ideal.amount.get() as usize <= heap.seed().available() {
            ideal
        } else {
            self
        };
        loop {
            match unsafe {
                heap.try_grow(growth.capacity.nonzero(), growth.amount, *tail..state.head)
            } {
                Ok(()) => {
                    state.cap = growth.capacity;
                    state.head -= *tail;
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
    fn append_at<I: owners::Known>(&mut self, end: usize, src: I) {
        let data = buffer::raw::Header::data(self.buf.as_ptr()).as_ptr();
        let target = data.wrapping_add(self.head as usize);
        unsafe { write::raw::publish((&mut self.head, target), &src, end) };
    }

    fn try_full(
        &mut self,
        tail: &mut u32,
        required: Capacity<MAX_CAPACITY>,
        ideal: Capacity<MAX_CAPACITY>,
    ) -> Result<(), alloc::Error<P::Failure>> {
        let Some(growth) = Growth::new(self.cap, required) else {
            let Some(heap) = buffer::raw::Heap::try_borrow(&mut self.buf) else {
                return self.fresh(tail, self.cap, required);
            };
            let start = *tail;
            let len = self.head - start;
            if start != 0 && len != 0 {
                let pointer = heap.as_mut_ptr().cast::<u8>();
                // SAFETY: this is the sole owner of the initialized suffix.
                unsafe { sealed::compact(pointer, start as usize, len as usize) };
            }
            self.head = len;
            *tail = 0;
            return Ok(());
        };
        let ideal = Growth::new(self.cap, ideal).unwrap_or(growth);
        growth.apply(self, tail, ideal)
    }

    fn fresh(
        &mut self,
        tail: &mut u32,
        ideal: Capacity<MAX_CAPACITY>,
        required: Capacity<MAX_CAPACITY>,
    ) -> Result<(), alloc::Error<P::Failure>> {
        // SAFETY: the owner's cursor lies within this unchanged initialized prefix.
        let first = unsafe { buffer::raw::Prefix::as_slice(self).get_unchecked(*tail as usize..) };
        *self = Self::try_allocate(self.buf.seed(), ideal, required, first)?;
        *tail = 0;
        Ok(())
    }
}

impl Window<resident::Budget<'_>, { u32::MAX as usize }> {
    /// Consumes strict growth bound to this unchanged exclusive state.
    pub(in crate::buffer) fn try_reserve(
        reserve: staging::Reserve<(&mut Self, &mut u32), ()>,
    ) -> Result<(), alloc::Error<credit::Error>> {
        let ((state, tail), target, ()) = reserve.into_parts();
        let growth = Growth {
            capacity: target.into(),
            amount: num::NonZero::<u32>::MIN.saturating_add(target.get() - state.cap.get() - 1),
        };
        growth.apply(state, tail, growth)
    }
}

impl<P: buffer::raw::Policy, const MAX_CAPACITY: usize> Window<P, MAX_CAPACITY> {
    fn try_allocate(
        seed: P,
        ideal: Capacity<MAX_CAPACITY>,
        need: Capacity<MAX_CAPACITY>,
        prefix: &[u8],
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
        unsafe { buffer::raw::Transfer::copy_to(prefix, heap.as_mut_ptr().cast()) };
        Ok(Self {
            buf: heap.into_shared(),
            cap,
            head: prefix.len() as u32,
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
        let need = match num::NonZero::new(src.len()) {
            Some(n) if n > capacity => {
                Capacity::try_new(n).map_err(storage::AllocError::Capacity)?
            }
            _ => initial,
        };
        let state = Window::try_allocate((), initial.grow(need), need, src)?;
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
        if !crate::mem::raw::Edge::is_unique(&*state.buf) {
            state.fresh(tail, state.cap, state.cap)?;
        }
        // SAFETY: uniqueness admission or fresh replacement retains this exact
        // initialized suffix exclusively for the original mutable owner loan.
        Ok(unsafe {
            sealed::range_mut(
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
                && let Some(end) = state.end(bytes.len())
            {
                state.append_at(end, bytes);
                return Ok(());
            }
            let required = Capacity::try_append(snapshot, bytes.len())
                .map_err(storage::AllocError::Capacity)?;
            return try_store::<false, _, MAX>(snapshot, bytes, required);
        }
        let (src, required) =
            Capacity::try_slices(snapshot, &slices).map_err(storage::AllocError::Capacity)?;
        try_store::<true, _, MAX>(snapshot, src, required)
    }

    pub(in crate::buffer) fn init<I: buffer::raw::Initializer>(
        snapshot: &mut Snapshot<MAX>,
        source: I,
    ) -> Result<(), storage::AllocError> {
        let added = source.len();
        let (state, end) = if let Some(state) = &mut snapshot.state
            && let Some(end) = state.end(added)
        {
            (state, end as u32)
        } else if let Some(required) =
            Capacity::try_append(snapshot, added).map_err(storage::AllocError::Capacity)?
        {
            (reserve(snapshot, required)?, required.get())
        } else {
            unsafe { source.initialize(write::Output::from_mut(&mut [])) };
            return Ok(());
        };
        let target = buffer::raw::Header::data(state.buf.as_ptr()).as_ptr();
        unsafe {
            let start = target.add(state.head as usize).cast();
            source.initialize(write::Output::from_mut(slice::from_raw_parts_mut(
                start, added,
            )));
        }
        state.head = end;
        Ok(())
    }
}

fn try_store<const CHECK_SPARE: bool, I: owners::Known, const MAX: usize>(
    snapshot: &mut Snapshot<MAX>,
    src: I,
    required: Option<Capacity<MAX>>,
) -> Result<(), storage::AllocError> {
    let Some(required) = required else {
        return Ok(());
    };
    if CHECK_SPARE
        && let Some(state) = &mut snapshot.state
        && let Some(end) = state.end(src.len())
    {
        state.append_at(end, src);
    } else {
        reserve(snapshot, required)?.append_at(required.get() as usize, src);
    }
    Ok(())
}

fn reserve<const MAX: usize>(
    snapshot: &mut Snapshot<MAX>,
    required: Capacity<MAX>,
) -> Result<&mut Window<(), MAX>, storage::AllocError> {
    match &mut snapshot.state {
        Some(state) => {
            state.try_full(&mut snapshot.tail, required, state.cap.grow(required))?;
            Ok(state)
        }
        slot @ None => Ok(slot.insert(Window::try_allocate((), required, required, &[])?)),
    }
}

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
