use std::{mem, num::NonZero, ops, ptr};

use crate::{
    alloc,
    buffer::{
        self, pool, resident, segments, storage,
        storage::regions,
        write::{self, Append, Sink as _, consume},
    },
    mem::{Rejected, rc},
};

/// Zero-length byte extent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Zero;

/// One byte owner whose exposed mutations preserve a nonempty initialized extent.
#[derive(Debug)]
#[repr(transparent)]
pub struct NonEmpty<T>(T);

impl<T: buffer::raw::Source> NonEmpty<T> {
    /// # Safety
    /// This exact source must expose a nonempty visible extent.
    pub(in crate::buffer) unsafe fn assume(value: T) -> Self {
        Self(value)
    }

    pub fn try_new(value: T) -> Result<Self, Rejected<T, Zero>> {
        if value.as_ref().is_empty() {
            return Err(Rejected::new(value, Zero));
        }
        Ok(Self(value))
    }
}

impl<T> NonEmpty<T> {
    pub const fn as_inner(&self) -> &T {
        &self.0
    }

    pub fn into_storage(self) -> T {
        self.0
    }
}

impl From<NonEmpty<storage::Owned>> for NonEmpty<storage::Shared> {
    fn from(value: NonEmpty<storage::Owned>) -> Self {
        let owner = mem::ManuallyDrop::new(value.0);
        // SAFETY: the positive initialized prefix proves this unique heap is present.
        let heap = unsafe { ptr::read(crate::mem::raw::initialized(&owner.allocation)) };
        // SAFETY: consuming the same owner transfers its nonempty initialized range once.
        let shared = unsafe { buffer::raw::Header::into_range(heap.into_shared(), 0, owner.len) };
        Self(shared.into())
    }
}

impl NonEmpty<pool::Span> {
    pub fn try_append<const N: usize>(
        mut value: pool::Span,
        source: &[u8; N],
    ) -> Result<Self, consume::Error> {
        const { assert!(N != 0) };
        value.try_append(source)?.commit();
        Ok(Self(value))
    }
}

impl<'a> From<&'a mut NonEmpty<pool::Span>> for write::raw::Spare<'a> {
    fn from(value: &'a mut NonEmpty<pool::Span>) -> Self {
        write::SpareExt::spare(&mut value.0)
    }
}

impl From<NonEmpty<pool::Span>> for NonEmpty<storage::Shared> {
    fn from(value: NonEmpty<pool::Span>) -> Self {
        // SAFETY: every exposed mutation preserves this exact span's positive prefix.
        let len = unsafe { NonZero::new_unchecked(value.0.len()) };
        // SAFETY: consuming the original span transfers the initialized range and edge.
        Self(unsafe { pool::raw::into_nonempty(value.0, 0, len) }.into())
    }
}

impl ops::DerefMut for NonEmpty<pool::Span> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.as_mut_slice()
    }
}

impl NonEmpty<Vec<u8>> {
    /// Appending the first byte establishes the proof on this exact allocation.
    pub fn try_push(mut value: Vec<u8>, byte: u8) -> Result<Self, Rejected<Vec<u8>, alloc::Error>> {
        if let Err(error) = value.write_byte(byte) {
            return Err(Rejected::new(value, error));
        }
        Ok(Self(value))
    }

    pub fn try_resize(
        mut value: Vec<u8>,
        len: NonZero<usize>,
        byte: u8,
    ) -> Result<Self, Rejected<Vec<u8>, alloc::Error>> {
        let added = len.get().saturating_sub(value.len());
        if let Err(error) = Append::new(&mut value).try_fill(added, byte) {
            return Err(Rejected::new(value, error));
        }
        value.truncate(len.get());
        Ok(Self(value))
    }

    pub fn truncate(&mut self, len: NonZero<usize>) {
        self.0.truncate(len.get());
    }
}

impl<'a> From<&'a mut NonEmpty<Vec<u8>>> for Append<'a> {
    fn from(value: &'a mut NonEmpty<Vec<u8>>) -> Self {
        Append::new(&mut value.0)
    }
}

impl<T: AsRef<[u8]>> AsRef<[u8]> for NonEmpty<T> {
    fn as_ref(&self) -> &[u8] {
        self.0.as_ref()
    }
}

impl<T: buffer::Residency> buffer::Residency for NonEmpty<T> {
    fn resident(&self) -> usize {
        self.0.resident()
    }
}

impl<T: AsRef<[u8]>> ops::Deref for NonEmpty<T> {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        self.0.as_ref()
    }
}

impl ops::DerefMut for NonEmpty<Vec<u8>> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.as_mut_slice()
    }
}

impl<T: AsRef<[u8]>> NonEmpty<T> {
    pub(in crate::buffer) fn chunk(&self) -> buffer::raw::Chunk<'_> {
        // SAFETY: this owner retains the complete admitted nonempty span.
        unsafe { buffer::raw::Chunk::new(self.as_ref()) }
    }

    pub fn len(&self) -> NonZero<usize> {
        // SAFETY: admission requires a stable source, and every exposed mutation
        // preserves at least one byte on this exact owner.
        unsafe { NonZero::new_unchecked(self.0.as_ref().len()) }
    }
}

// SAFETY: the wrapper preserves its immutable source extent through shared access.
unsafe impl<T: buffer::raw::Source> buffer::raw::Source for NonEmpty<T> {}

// SAFETY: consuming the nonempty proof returns the exact original owner unchanged.
unsafe impl<T> crate::mem::raw::Convert<T> for NonEmpty<T> {
    fn into(self) -> T {
        self.0
    }
}

impl<'d> From<NonEmpty<&'d [u8]>> for NonEmpty<storage::Shared<resident::State<'d>>> {
    fn from(source: NonEmpty<&'d [u8]>) -> Self {
        Self(storage::Shared::<resident::State<'_>>::from(source.0))
    }
}

impl From<regions::Init> for NonEmpty<storage::Shared> {
    fn from(source: regions::Init) -> Self {
        Self(source.into_buf().into())
    }
}

impl TryFrom<NonEmpty<&[u8]>> for NonEmpty<storage::Shared> {
    type Error = storage::AllocError;

    fn try_from(source: NonEmpty<&[u8]>) -> Result<Self, Self::Error> {
        let len = source.len();
        let capacity = NonZero::<u32>::try_from(len).map_err(|_| {
            storage::AllocError::Capacity(consume::Error::new(len, u32::MAX as usize))
        })?;
        // SAFETY: this admitted positive slice retains exactly capacity initialized bytes.
        let init = unsafe { regions::try_init(capacity, source.0, ()) }?;
        Ok(Self::from(init))
    }
}

impl TryFrom<NonEmpty<Vec<u8>>> for NonEmpty<storage::Shared> {
    type Error = alloc::Exhausted;

    fn try_from(mut source: NonEmpty<Vec<u8>>) -> Result<Self, Self::Error> {
        regions::Header::try_allocate(&mut source.0).map(Self)
    }
}

impl<'d, const N: usize> From<&'d [u8; N]> for NonEmpty<storage::Shared<resident::State<'d>>> {
    fn from(bytes: &'d [u8; N]) -> Self {
        const { assert!(N != 0) };
        Self(storage::Shared::<resident::State<'_>>::from(
            bytes.as_slice(),
        ))
    }
}

impl<T: buffer::raw::Segment> NonEmpty<T> {
    pub fn try_clone(&self) -> Result<Self, rc::Error> {
        NonEmpty(buffer::View::new(&self.0)).try_retain()
    }

    pub(in crate::buffer) fn tail(&mut self, amount: usize) -> Option<segments::Tail<'_, T>> {
        segments::Tail::new(&mut self.0, amount)
    }

    /// # Safety
    /// The amount is a strict prefix of this unchanged nonempty owner.
    pub(in crate::buffer) unsafe fn consume(&mut self, amount: NonZero<usize>) {
        let extent = unsafe { self.0.extent() };
        *extent = unsafe { extent.restrict(amount.get()..extent.len()) };
    }

    /// # Safety
    /// The amount is strictly below this owner's length and the edge was retained from its backing.
    pub(in crate::buffer) unsafe fn split(
        &mut self,
        amount: NonZero<usize>,
        edge: T::Backing,
    ) -> Self {
        let extent = unsafe { self.0.extent() };
        let prefix = unsafe { extent.restrict(0..amount.get()) };
        *extent = unsafe { extent.restrict(amount.get()..extent.len()) };
        Self(unsafe { prefix.bind(edge) }.into())
    }
}

impl<'d> From<NonEmpty<storage::Shared>> for NonEmpty<storage::Shared<resident::State<'d>>> {
    fn from(owner: NonEmpty<storage::Shared>) -> Self {
        Self(storage::Shared::<resident::State<'_>>::from(owner.0))
    }
}

impl<'d> From<NonEmpty<&mut storage::Shared<resident::State<'d>>>>
    for NonEmpty<storage::Shared<resident::State<'d>>>
{
    fn from(source: NonEmpty<&mut storage::Shared<resident::State<'d>>>) -> Self {
        Self(mem::take(source.0))
    }
}

impl<'a, T: buffer::raw::Segment> NonEmpty<buffer::View<'a, T>> {
    pub(in crate::buffer) fn clamp(source: &'a T, start: usize, end: usize) -> Option<Self> {
        let bytes = source.as_ref();
        let end = end.min(bytes.len());
        if start >= end {
            return None;
        }
        Some(Self(buffer::View {
            source,
            proof: &bytes[start..end],
        }))
    }

    pub(in crate::buffer) fn try_retain(&self) -> Result<NonEmpty<T>, rc::Error> {
        T::try_share(self).map(NonEmpty)
    }
}

const _: () = {
    assert!(size_of::<NonEmpty<Vec<u8>>>() == size_of::<Vec<u8>>());
    assert!(size_of::<Option<NonEmpty<Vec<u8>>>>() == size_of::<Option<Vec<u8>>>());
    assert!(
        size_of::<NonEmpty<storage::Shared<resident::State<'static>>>>()
            == size_of::<storage::Shared<resident::State<'static>>>()
    );
    assert!(
        align_of::<NonEmpty<storage::Shared<resident::State<'static>>>>()
            == align_of::<storage::Shared<resident::State<'static>>>()
    );
    assert!(
        size_of::<Option<NonEmpty<storage::Shared<resident::State<'static>>>>>()
            == size_of::<Option<storage::Shared<resident::State<'static>>>>()
    );
    assert!(size_of::<NonEmpty<storage::Shared>>() == size_of::<storage::Shared>());
    assert!(align_of::<NonEmpty<storage::Shared>>() == align_of::<storage::Shared>());
    assert!(size_of::<Option<NonEmpty<storage::Shared>>>() == size_of::<Option<storage::Shared>>());
    assert!(
        size_of::<NonEmpty<buffer::View<'static, storage::Shared>>>()
            == size_of::<buffer::View<'static, storage::Shared>>()
    );
};
