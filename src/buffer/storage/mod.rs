use std::{convert, num, ops, ptr, vec};

pub use owned::{
    Owned,
    exact::Exact,
    nonempty::{NonEmpty, Zero},
};
pub use str::Str;

use crate::{
    buffer,
    buffer::{
        bytes::{self, bounded},
        hold, pool,
        pool::owners,
        resident,
        write::consume::{self, scope},
    },
    mem::rc,
};
use provided::{Frozen as _, account};

pub mod alloc;
pub mod backing;
pub mod inline;
mod owned;
pub mod provided;
pub mod range;
pub mod regions;
mod str;

/// Immutable initialized bytes inseparably paired with their retaining owner.
#[derive(Debug)]
#[repr(C)]
pub struct Shared<O = Option<regions::Tag>> {
    owner: O,
    bytes: regions::Extent,
}

/// Failure to represent or allocate one storage owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocError<E = convert::Infallible> {
    Capacity(consume::Error),
    Exhausted(crate::alloc::Exhausted),
    Budget(E),
}

impl<E> From<alloc::Error<E>> for AllocError<E> {
    fn from(error: alloc::Error<E>) -> Self {
        match error {
            alloc::Error::Budget(error) => Self::Budget(error),
            alloc::Error::Allocation(error) => Self::Exhausted(error),
        }
    }
}

impl From<convert::Infallible> for AllocError {
    fn from(never: convert::Infallible) -> Self {
        match never {}
    }
}

/// Failure to construct an [`Owned`] buffer within a caller-supplied capacity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildError<E> {
    /// The requested length exceeds the buffer representation.
    Capacity(consume::Error),
    /// The allocator could not materialize the validated capacity.
    Exhausted(crate::alloc::Exhausted),
    /// The encoder returned an error.
    Build(E),
    /// The encoder completed without initializing the exact span.
    Length(consume::Error),
}

const _: () = assert!(size_of::<BuildError<consume::Error>>() == 3 * size_of::<usize>());

impl<E> From<AllocError> for BuildError<E> {
    fn from(error: AllocError) -> Self {
        match error {
            AllocError::Capacity(error) => Self::Capacity(error),
            AllocError::Exhausted(error) => Self::Exhausted(error),
        }
    }
}

impl<O> Shared<O> {
    pub(in crate::buffer) const fn empty(owner: O) -> Self {
        Self {
            owner,
            bytes: regions::Extent::EMPTY,
        }
    }

    pub(in crate::buffer) const fn owner(&self) -> &O {
        &self.owner
    }

    pub const fn len(&self) -> usize {
        self.bytes.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.bytes.len() == 0
    }
}

impl<O: buffer::raw::Retain> Shared<O> {
    pub fn try_clone(&self) -> Result<Self, rc::Error> {
        Ok(Self {
            owner: self.owner.try_retain()?,
            bytes: regions::Extent(self.bytes.0),
        })
    }
}

impl Shared {
    pub fn try_copy(bytes: &[u8]) -> Result<Self, AllocError> {
        Exact::try_copy(bytes).map(Exact::into_shared)
    }

    pub fn try_get(&self, range: impl ops::RangeBounds<usize>) -> Result<Option<Self>, rc::Error> {
        let start = range.start_bound().cloned();
        if let ops::Bound::Excluded(usize::MAX) = start {
            return Ok(None);
        }
        let bytes = self.as_ref().get((start, range.end_bound().cloned()));
        drop(range);
        let Some(bytes) = bytes else {
            return Ok(None);
        };
        if bytes.is_empty() {
            return Ok(Some(Self::empty(None)));
        }
        buffer::View {
            source: self,
            proof: bytes,
        }
        .try_clone()
        .map(Some)
    }
}

impl<O: regions::End> Shared<O> {
    pub fn project(
        self,
        visible: ops::Range<usize>,
    ) -> Result<Self, crate::mem::Rejected<Self, range::Error>> {
        buffer::raw::Store::try_project(self, visible)
    }

    pub fn try_split<const N: usize>(mut self) -> Result<([u8; N], Self), consume::Error> {
        let bytes = self.as_ref();
        let end = bytes.len();
        let head = bytes.first_chunk::<N>().ok_or_else(|| {
            consume::Error::new(
                num::NonZero::<usize>::MIN.saturating_add(N.saturating_sub(1)),
                end,
            )
        })?;
        let head = *head;
        // SAFETY: splitting this source admitted N before its tail is projected.
        buffer::raw::Store::project(unsafe { buffer::raw::Input::from_parts(&mut self, N..end) });
        Ok((head, self))
    }
}

impl<O: regions::Empty> Shared<O> {
    pub const fn new() -> Self {
        Self::empty(O::EMPTY)
    }

    pub fn clear(&mut self) {
        *self = Self::new();
    }
}

impl<'d, L: provided::raw::Layout> Shared<provided::raw::Owner<'d, L>> {
    /// Checks admission against this source's exact budget lifetime.
    pub fn try_account(
        &self,
        budget: &resident::Budget<'d>,
    ) -> Result<
        Shared<Option<crate::mem::raw::Owner<provided::raw::Registration<'d, L>>>>,
        account::Cause,
    > {
        provided::raw::Slice::from_view(buffer::View::new(self)).try_account(budget)
    }

    pub fn try_get(
        &self,
        range: ops::Range<usize>,
        budget: &resident::Budget<'d>,
    ) -> Result<
        Shared<Option<crate::mem::raw::Owner<provided::raw::Registration<'d, L>>>>,
        account::Error,
    > {
        let view = buffer::View::new(self)
            .try_get(range)
            .map_err(account::Error::Range)?;
        provided::raw::Slice::from_view(view)
            .try_account(budget)
            .map_err(account::Error::Account)
    }
}

impl<'d> Shared<resident::State<'d>> {
    /// Transfers independent backing or a uniquely owned resident allocation.
    /// Resident transfers refund their domain charge without changing the range.
    /// A backing that cannot become independent is returned unchanged.
    pub fn try_owned(mut self) -> Result<Shared, Self> {
        if let resident::Kind::Resident(owner) = &mut self.owner.0 {
            // SAFETY: this exclusive match transfers the actual Rc. try_own has
            // no external execution, and both outcomes republish its owner here.
            let owner = unsafe { ptr::read(owner) };
            let owner = match buffer::raw::Header::try_own(owner) {
                Ok(owner) => resident::Kind::Owned(regions::Tag::allocation(owner)),
                Err(owner) => resident::Kind::Resident(owner),
            };
            // SAFETY: the previous Rc was consumed; this writes its sole resulting owner.
            unsafe { ptr::write(&mut self.owner.0, owner) };
        }
        self.try_detach()
    }

    pub fn try_detach(self) -> Result<Shared, Self> {
        let Self { owner, bytes } = self;
        let owner = match owner.0 {
            resident::Kind::Owned(owner) => Some(owner),
            resident::Kind::Static => None,
            resident::Kind::Slice if bytes.len() == 0 => None,
            kind => {
                return Err(Self {
                    owner: resident::State(kind),
                    bytes,
                });
            }
        };
        Ok(Shared { owner, bytes })
    }

    pub fn scope(&self) -> Option<&Self> {
        match &self.owner.0 {
            resident::Kind::Owned(_) | resident::Kind::Static => None,
            resident::Kind::Slice if self.is_empty() => None,
            resident::Kind::Slice
            | resident::Kind::Resident(_)
            | resident::Kind::Accounted(_)
            | resident::Kind::Provided(_)
            | resident::Kind::Fixed(_) => Some(self),
        }
    }
}

impl<'d> Shared<hold::Owner<'d>> {
    pub const EMPTY: Self = Shared::empty(hold::Owner(hold::Backing::Shared(resident::State(
        resident::Kind::Slice,
    ))));
}

impl<O> AsRef<[u8]> for Shared<O> {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: this owner borrow retains the unchanged initialized extent.
        unsafe { self.bytes.0.as_ref() }
    }
}

impl<O: regions::Empty> Default for Shared<O> {
    fn default() -> Self {
        Self::new()
    }
}

impl<O: buffer::Residency> buffer::Residency for Shared<O> {
    fn resident(&self) -> usize {
        self.owner.resident()
    }
}

impl TryFrom<&mut vec::Vec<u8>> for Shared {
    type Error = crate::alloc::Exhausted;

    fn try_from(source: &mut vec::Vec<u8>) -> Result<Self, Self::Error> {
        if source.is_empty() {
            *source = vec::Vec::new();
            return Ok(Self::new());
        }
        regions::Header::try_allocate(source)
    }
}

impl From<Shared<crate::mem::raw::Owner<buffer::raw::Header<()>>>> for Shared {
    fn from(region: Shared<crate::mem::raw::Owner<buffer::raw::Header<()>>>) -> Self {
        Self {
            owner: Some(regions::Tag::allocation(region.owner)),
            bytes: region.bytes,
        }
    }
}

impl<L, M> From<Shared<Option<owners::Edge<owners::Plain<L>, M>>>> for Shared
where
    owners::Plain<L>: buffer::raw::Backing,
{
    fn from(region: Shared<Option<owners::Edge<owners::Plain<L>, M>>>) -> Self {
        Self {
            owner: region.owner.map(regions::Tag::pool),
            bytes: region.bytes,
        }
    }
}

impl<'a: 'd, 'd> From<&'a [u8]> for Shared<resident::State<'d>> {
    fn from(bytes: &'a [u8]) -> Self {
        Self {
            owner: resident::State(resident::Kind::Slice),
            bytes: regions::Extent::from_bytes(bytes),
        }
    }
}

impl<'d, O: resident::Backing<'d>> From<Shared<O>> for Shared<resident::State<'d>> {
    fn from(region: Shared<O>) -> Self {
        Self {
            owner: resident::State(region.owner.into()),
            bytes: region.bytes,
        }
    }
}

impl<'d> From<Owned<resident::Budget<'d>>> for Shared<resident::State<'d>> {
    fn from(owner: Owned<resident::Budget<'d>>) -> Self {
        owner.into_shared().map(Into::into).unwrap_or_default()
    }
}

impl<'d> From<Shared<hold::Owner<'d>>> for Shared<resident::State<'d>> {
    fn from(value: Shared<hold::Owner<'d>>) -> Self {
        let Shared { bytes, owner } = value;
        let owner = match owner.0 {
            hold::Backing::Unique(heap) => {
                resident::State(resident::Kind::Resident(heap.into_shared()))
            }
            hold::Backing::Shared(owner) => owner,
        };
        Self { owner, bytes }
    }
}

impl<'d, L: provided::raw::Layout>
    From<bounded::Value<Shared<Option<crate::mem::raw::Owner<provided::raw::Registration<'d, L>>>>>>
    for Shared<resident::State<'d>>
where
    resident::Kind<'d>: From<crate::mem::raw::Owner<provided::raw::Registration<'d, L>>>,
{
    fn from(
        bytes: bounded::Value<
            Shared<Option<crate::mem::raw::Owner<provided::raw::Registration<'d, L>>>>,
        >,
    ) -> Self {
        bytes.0.into()
    }
}

impl<'d> From<Owned<resident::Budget<'d>>> for Shared<hold::Owner<'d>> {
    fn from(value: Owned<resident::Budget<'d>>) -> Self {
        let bytes = regions::Extent::from_bytes(value.as_ref());
        let owner = match value.allocation {
            Some(heap) => hold::Backing::Unique(heap),
            None => hold::Backing::Shared(resident::State(resident::Kind::Slice)),
        };
        Self {
            owner: hold::Owner(owner),
            bytes,
        }
    }
}

impl<'d> From<Shared<resident::State<'d>>> for Shared<hold::Owner<'d>> {
    fn from(value: Shared<resident::State<'d>>) -> Self {
        Self {
            owner: hold::Owner(hold::Backing::Shared(value.owner)),
            bytes: value.bytes,
        }
    }
}

impl<'d, O: resident::Backing<'d>> From<Shared<O>> for Shared<hold::Owner<'d>> {
    fn from(value: Shared<O>) -> Self {
        Self {
            owner: hold::Owner(hold::Backing::Shared(resident::State(value.owner.into()))),
            bytes: value.bytes,
        }
    }
}

impl bytes::TryRetain for Shared {
    fn try_retain(self) -> Result<Self, AllocError> {
        Ok(self)
    }
}

impl<L> bytes::TryRetain for Shared<Option<owners::Edge<owners::Plain<L>, pool::Borrowed<'_>>>>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    fn try_retain(self) -> Result<Shared, AllocError> {
        Ok(self.into())
    }
}

// SAFETY: the paired owner retains the initialized extent until consumption.
unsafe impl<O: regions::End> buffer::raw::Consume for Shared<O> {
    fn consume<const MAX: u32>(prefix: buffer::raw::Input<&mut Self, scope::Prefix<MAX>>) {
        buffer::raw::Store::advance(prefix);
    }
}

// SAFETY: the paired owner retains its initialized extent and empty-storage policy.
unsafe impl<O: regions::End> buffer::raw::Store for Shared<O> {
    fn empty() -> Option<Self> {
        O::EMPTY.map(Self::empty)
    }

    fn restrict(slice: buffer::raw::Input<&mut Self, ops::Range<usize>>) {
        let (target, range) = slice.into_parts();
        // SAFETY: the exclusive operation retains this owner's selected initialized extent.
        target.bytes = unsafe { target.bytes.restrict(range) };
    }
}

// SAFETY: the sealed owner retains its exact extent; projection only narrows it.
unsafe impl<O> buffer::raw::Segment for Shared<O>
where
    O: regions::End + buffer::Residency + buffer::raw::Retain,
    Self: buffer::raw::Seal,
{
    unsafe fn extent(&mut self) -> &mut regions::Extent {
        &mut self.bytes
    }

    fn try_share(view: &NonEmpty<buffer::View<'_, Self>>) -> Result<Self, rc::Error> {
        view.as_inner().try_clone()
    }
}

const _: () = {
    assert!(size_of::<Shared>() == 3 * size_of::<usize>());
    assert!(size_of::<Option<Shared>>() == 3 * size_of::<usize>());
    assert!(
        size_of::<Shared<Option<owners::Edge<owners::Plain, pool::Borrowed<'static>>>>>()
            == 3 * size_of::<usize>()
    );
    assert!(size_of::<Result<Shared, rc::Error>>() == size_of::<Shared>());
    assert!(size_of::<Shared<resident::State<'static>>>() == 4 * size_of::<usize>());
    assert!(size_of::<Option<Shared<resident::State<'static>>>>() == 4 * size_of::<usize>());
    assert!(
        size_of::<Shared<hold::Owner<'static>>>() == size_of::<Shared<resident::State<'static>>>()
    );
    assert!(
        size_of::<Option<Shared<hold::Owner<'static>>>>()
            == size_of::<Shared<hold::Owner<'static>>>()
    );
    assert!(
        size_of::<
            buffer::raw::Input<
                &'static mut Shared<resident::State<'static>>,
                consume::scope::Prefix<8>,
            >,
        >() == 2 * size_of::<usize>()
    );
    assert!(
        size_of::<
            Option<
                buffer::raw::Input<
                    &'static mut Shared<resident::State<'static>>,
                    consume::scope::Prefix<8>,
                >,
            >,
        >() == 2 * size_of::<usize>()
    );
};
