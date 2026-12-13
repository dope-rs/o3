use crate::{
    buffer,
    mem::{credit, slot},
};
use std::{num, ops};

use storage::{alloc, sealed::share};

use crate::buffer::{resident, storage, write::consume};

pub(super) mod exact;
pub(super) mod sealed;

/// Construction and ownership transitions for one initialized byte allocation.
#[derive(Debug)]
#[repr(C)]
pub struct Owned<P: buffer::raw::Policy = ()> {
    pub(in crate::buffer::storage) allocation: Option<buffer::raw::Heap<P>>,
    pub(in crate::buffer::storage) len: u32,
}

impl Owned {
    pub fn try_with(capacity: usize) -> Result<Self, storage::AllocError> {
        Self::try_admitted((), admit(capacity)?)
    }

    /// Reserves a total capacity while preserving the initialized bytes.
    /// Smaller targets leave the allocation unchanged.
    pub fn try_reserve(
        &mut self,
        target: num::NonZero<u32>,
    ) -> Result<(), crate::alloc::Exhausted> {
        grow(&mut self.allocation, (), target).map_err(alloc::Error::into_alloc)
    }

    #[must_use]
    pub fn freeze(self) -> storage::Shared {
        share(self).map(Into::into).unwrap_or_default()
    }
}

impl<P: buffer::raw::Policy> AsRef<[u8]> for Owned<P> {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl<P: buffer::raw::Policy> AsMut<[u8]> for Owned<P> {
    fn as_mut(&mut self) -> &mut [u8] {
        self
    }
}

impl<P: buffer::raw::Policy> Owned<P> {
    pub(in crate::buffer) const EMPTY: Self = Self {
        allocation: None,
        len: 0,
    };

    pub(in crate::buffer) fn try_admitted(
        seed: P,
        capacity: Option<num::NonZero<u32>>,
    ) -> Result<Self, storage::AllocError<P::Failure>> {
        Ok(Self {
            allocation: capacity
                .map(|size| buffer::raw::Heap::try_new(seed, size))
                .transpose()?,
            len: 0,
        })
    }
}

const _: () = assert!(size_of::<Owned<()>>() == 2 * size_of::<usize>());

/// Unique bytes charged to one resident domain.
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

    pub fn try_copy<'p, T: From<Self>, B>(
        source: Option<buffer::raw::Slices<'_, 1>>,
        budget: resident::Budget<'d>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, alloc::Error<credit::Error>> {
        let owner = match source {
            Some(source) => source.try_init(budget)?.into_owned(),
            None => Self::EMPTY,
        };
        Ok(out.insert(T::from(owner)))
    }

    pub fn try_slice<'p, T: From<Self>, B>(
        budget: resident::Budget<'d>,
        bytes: &[u8],
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, resident::AllocError> {
        let source =
            buffer::raw::Slices::try_new([bytes]).map_err(resident::AllocError::Capacity)?;
        Ok(Self::try_copy(source, budget, out)?)
    }

    pub fn try_charge(charge: resident::Charge<'d>) -> Result<Self, storage::AllocError> {
        Ok(Self {
            allocation: buffer::raw::Heap::try_charge(charge)?,
            len: 0,
        })
    }

    pub fn try_allocate(
        budget: resident::Budget<'d>,
        capacity: usize,
    ) -> Result<Self, storage::AllocError<credit::Error>> {
        Self::try_admitted(budget, admit(capacity)?)
    }

    /// Reserves a total capacity while preserving the initialized bytes.
    /// `seed` is used only without an allocation; growth retains the original domain.
    pub fn try_reserve(
        &mut self,
        seed: resident::Budget<'d>,
        target: usize,
    ) -> Result<(), storage::AllocError<credit::Error>> {
        if let Some(target) = admit(target)? {
            grow(&mut self.allocation, seed, target)?;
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

fn admit<E>(capacity: usize) -> Result<Option<num::NonZero<u32>>, storage::AllocError<E>> {
    consume::Error::check(capacity, u32::MAX as usize).map_err(storage::AllocError::Capacity)?;
    Ok(num::NonZero::new(capacity as u32))
}

fn grow<P: buffer::raw::Policy>(
    current: &mut Option<buffer::raw::Heap<P>>,
    seed: P,
    target: num::NonZero<u32>,
) -> Result<(), alloc::Error<P::Failure>> {
    match current {
        Some(heap) => heap.try_reserve(target),
        None => {
            *current = Some(buffer::raw::Heap::try_new(seed, target)?);
            Ok(())
        }
    }
}
