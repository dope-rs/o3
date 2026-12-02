use crate::{buffer, mem::credit};
use std::{mem, num, ops, ptr, slice};

use storage::alloc;

use crate::buffer::{
    bytes::bounded,
    resident, storage,
    write::{self, consume},
};

pub(super) mod exact;
pub(super) mod nonempty;

/// Construction and ownership transitions for one initialized byte allocation.
#[derive(Debug)]
#[repr(C)]
pub struct Owned<P: buffer::raw::Policy = ()> {
    pub(in crate::buffer::storage) allocation: Option<buffer::raw::Heap<P>>,
    pub(in crate::buffer::storage) len: u32,
}

impl Owned {
    pub fn try_with(capacity: usize) -> Result<Self, storage::AllocError> {
        use storage::AllocError;
        consume::Error::check(capacity, u32::MAX as usize).map_err(AllocError::Capacity)?;
        let capacity = capacity as u32;
        let Some(capacity) = num::NonZero::<u32>::new(capacity) else {
            return Ok(Self::EMPTY);
        };
        Self::try_nonzero(capacity)
    }

    pub(in crate::buffer) fn try_nonzero(
        capacity: num::NonZero<u32>,
    ) -> Result<Self, storage::AllocError> {
        let heap = buffer::raw::Heap::try_new((), capacity)
            .map_err(alloc::Error::into_alloc)
            .map_err(storage::AllocError::Exhausted)?;
        Ok(Self {
            allocation: Some(heap),
            len: 0,
        })
    }

    /// Reserves a total capacity while preserving the initialized bytes.
    /// Smaller targets leave the allocation unchanged.
    pub fn try_reserve(
        &mut self,
        target: num::NonZero<u32>,
    ) -> Result<(), crate::alloc::Exhausted> {
        match &mut self.allocation {
            Some(heap) => heap.try_reserve(target),
            None => buffer::raw::Heap::try_new((), target).map(|heap| self.allocation = Some(heap)),
        }
        .map_err(alloc::Error::into_alloc)
    }
}

impl<P: buffer::raw::Policy> write::Sink for Owned<P> {
    type Error = consume::Error;

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        // SAFETY: this exclusive prefix and suffix retain their admitted u32 capacity.
        unsafe { write::raw::try_slice(buffer::raw::Exclusive::spare_parts(self), bytes) }
    }

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error> {
        // SAFETY: this exclusive prefix and suffix retain their admitted u32 capacity.
        unsafe { write::raw::try_append(buffer::raw::Exclusive::spare_parts(self), slices) }
    }
}

impl<P: buffer::raw::Policy> write::Init for Owned<P> {
    fn try_init<I: buffer::raw::Initializer>(&mut self, source: I) -> Result<(), Self::Error> {
        // SAFETY: this exclusive prefix and suffix retain their admitted u32 capacity.
        unsafe { write::raw::try_initialize(buffer::raw::Exclusive::spare_parts(self), source) }
    }
}

impl Owned {
    #[must_use]
    pub fn freeze(self) -> storage::Shared {
        self.into_shared().map(Into::into).unwrap_or_default()
    }
}

impl<P: buffer::raw::Policy> AsRef<[u8]> for Owned<P> {
    fn as_ref(&self) -> &[u8] {
        buffer::raw::Prefix::as_slice(self)
    }
}

impl<P: buffer::raw::Policy> AsMut<[u8]> for Owned<P> {
    fn as_mut(&mut self) -> &mut [u8] {
        buffer::raw::Exclusive::as_mut_slice(self)
    }
}

impl<'a, P: buffer::raw::Policy> From<&'a mut Owned<P>>
    for write::raw::Slice<'a, &'a mut u32, u32>
{
    fn from(owner: &'a mut Owned<P>) -> Self {
        let (base, capacity) = match &mut owner.allocation {
            Some(heap) => (heap.as_mut_ptr(), heap.capacity().get() as usize),
            None => (ptr::NonNull::dangling().as_ptr(), 0),
        };
        // SAFETY: this unique heap retains its complete range and disjoint initialized count.
        let bytes = unsafe { slice::from_raw_parts_mut(base, capacity) };
        // SAFETY: the initialized prefix fits this allocation's admitted u32 capacity.
        unsafe { Self::from_parts(bytes, &mut owner.len) }
    }
}

impl<P: buffer::raw::Policy> Owned<P> {
    pub(in crate::buffer) fn into_shared(
        self,
    ) -> Option<storage::Shared<crate::mem::raw::Owner<buffer::raw::Header<P>>>> {
        let heap = self.allocation?;
        let len = num::NonZero::new(self.len)?;
        // SAFETY: Owned retains this live allocation's initialized prefix.
        Some(unsafe { buffer::raw::Header::into_range(heap.into_shared(), 0, len.get()) })
    }

    pub(in crate::buffer) const EMPTY: Self = Self {
        allocation: None,
        len: 0,
    };
}

impl<'d> Owned<resident::Budget<'d>> {
    pub fn try_compact(&mut self) -> Result<(), crate::alloc::Exhausted> {
        let Some(heap) = &mut self.allocation else {
            return Ok(());
        };
        let Some(capacity) = num::NonZero::new(self.len) else {
            *self = Self::EMPTY;
            return Ok(());
        };
        heap.try_compact(capacity)
    }
}

const _: () = assert!(size_of::<Owned<()>>() == 2 * size_of::<usize>());

/// Unique bytes charged to one resident domain.
impl<'d> Owned<resident::Budget<'d>> {
    pub fn try_copy<T: From<Self>>(
        source: &impl bounded::Source,
        budget: &resident::Budget<'d>,
        place: &mut mem::MaybeUninit<T>,
    ) -> Result<(), alloc::Error<credit::Error>> {
        let owner = match buffer::raw::Slices::from_source(source) {
            Some(source) => source.try_init(*budget)?.into_owned(),
            None => Self::EMPTY,
        };
        place.write(T::from(owner));
        Ok(())
    }

    pub fn try_slice<T: From<Self>>(
        budget: &resident::Budget<'d>,
        bytes: &[u8],
        place: &mut mem::MaybeUninit<T>,
    ) -> Result<(), resident::AllocError> {
        let owner =
            match buffer::raw::Slices::try_new([bytes]).map_err(resident::AllocError::Capacity)? {
                Some(source) => source.try_init(*budget)?.into_owned(),
                None => Self::EMPTY,
            };
        place.write(T::from(owner));
        Ok(())
    }

    /// Allocates against an existing debit without acquiring resident capacity again.
    /// Failure releases the consumed charge; a zero charge needs no allocation.
    pub fn try_charge(charge: resident::Charge<'d>) -> Result<Self, storage::AllocError> {
        Ok(Self {
            allocation: buffer::raw::Heap::try_charge(charge)?,
            len: 0,
        })
    }

    pub fn try_allocate(
        budget: &resident::Budget<'d>,
        capacity: usize,
    ) -> Result<Self, storage::AllocError<credit::Error>> {
        consume::Error::check(capacity, u32::MAX as usize)
            .map_err(storage::AllocError::Capacity)?;
        let capacity = capacity as u32;
        let storage = num::NonZero::<u32>::new(capacity)
            .map(|capacity| buffer::raw::Heap::try_new(*budget, capacity))
            .transpose()?;
        Ok(Self {
            allocation: storage,
            len: 0,
        })
    }

    /// Reserves a total capacity while preserving the initialized bytes.
    /// `seed` is used only without an allocation; growth retains the original domain.
    pub fn try_reserve(
        &mut self,
        seed: &resident::Budget<'d>,
        target: usize,
    ) -> Result<(), storage::AllocError<credit::Error>> {
        consume::Error::check(target, u32::MAX as usize).map_err(storage::AllocError::Capacity)?;
        let Some(target) = num::NonZero::new(target as u32) else {
            return Ok(());
        };
        match &mut self.allocation {
            Some(heap) => heap.try_reserve(target)?,
            None => self.allocation = Some(buffer::raw::Heap::try_new(*seed, target)?),
        }
        Ok(())
    }
}

const _: () =
    assert!(size_of::<storage::Owned<resident::Budget<'static>>>() == size_of::<usize>() * 2);

impl<P: buffer::raw::Policy> Default for Owned<P> {
    fn default() -> Self {
        Self::EMPTY
    }
}

// SAFETY: shared access cannot change the unique allocation or initialized range.
unsafe impl<P: buffer::raw::Policy> buffer::raw::Source for Owned<P> {}

// SAFETY: shared access through this exclusive loan preserves the original backing and prefix.
unsafe impl<P: buffer::raw::Policy> buffer::raw::Source for &mut Owned<P> {}

impl<P: buffer::raw::Policy> ops::Deref for Owned<P> {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        buffer::raw::Prefix::as_slice(self)
    }
}

impl<P: buffer::raw::Policy> ops::DerefMut for Owned<P> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        buffer::raw::Exclusive::as_mut_slice(self)
    }
}

impl<P: buffer::raw::Policy> Owned<P> {
    pub fn capacity(&self) -> usize {
        match &self.allocation {
            None => 0,
            Some(heap) => heap.capacity().get() as usize,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.len as usize
    }

    /// Returns the allocation pointer without borrowing its initialized prefix.
    pub fn as_mut_ptr(&mut self) -> *mut u8 {
        buffer::raw::Exclusive::as_mut_ptr(self).cast()
    }
}

// SAFETY: Owned owns its heap and tracks only its initialized prefix; an
// absent heap has length zero. Shared access cannot mutate either field.
unsafe impl<P: buffer::raw::Policy> buffer::raw::Prefix for Owned<P> {
    fn prefix(&self) -> (*mut mem::MaybeUninit<u8>, u32) {
        let pointer = self
            .allocation
            .as_ref()
            .map_or(ptr::NonNull::dangling().as_ptr(), |heap| {
                heap.as_ptr().cast_mut()
            });
        (pointer, self.len)
    }
}

// SAFETY: the heap is uniquely owned, disjoint from its length word, and
// every construction and write keeps that word within its u32 capacity.
unsafe impl<P: buffer::raw::Policy> buffer::raw::Exclusive for Owned<P> {
    fn as_mut_ptr(&mut self) -> *mut mem::MaybeUninit<u8> {
        buffer::raw::Prefix::prefix(self).0
    }

    fn len_mut(&mut self) -> &mut u32 {
        &mut self.len
    }

    fn capacity(&self) -> u32 {
        Owned::capacity(self) as u32
    }
}
