use std::{convert, ops, vec};

pub use owned::{
    Owned,
    exact::Exact,
    sealed::{Columns, Line, NonEmpty, Padded, Rewrite, Str, Suffix, Tagged},
};

use crate::{
    alloc::Exhausted,
    buffer,
    buffer::{
        bytes::{self, bounded},
        hold, pool,
        pool::owners,
        resident,
        write::consume,
    },
    mem::{Rejected, rc},
};
use provided::{Frozen as _, account};

pub mod alloc;
pub mod inline;
mod owned;
pub mod provided;
pub mod range;
pub mod raw;
pub(in crate::buffer) mod sealed;
pub mod text;

/// Immutable initialized bytes inseparably paired with their retaining owner.
#[derive(Debug)]
#[repr(C)]
pub struct Shared<O = Option<raw::Tag>> {
    owner: O,
    bytes: raw::Extent,
}

impl<O> AsRef<[u8]> for Shared<O> {
    fn as_ref(&self) -> &[u8] {
        raw::Extent::bytes(self)
    }
}

impl buffer::View<'_, Shared<resident::State<'_>>> {
    /// Retains this validated range when its existing owner is independent.
    /// A scoped owner returns `None` without retaining or copying its bytes.
    pub fn try_own(self) -> Result<Option<Shared>, rc::Error> {
        if self.is_empty() {
            return Ok(Some(Shared::new()));
        }
        let owner = match &self.source.owner.0 {
            resident::Kind::Owned(owner) => Some(buffer::raw::Retain::try_retain(owner)?),
            resident::Kind::Static => None,
            resident::Kind::Slice
            | resident::Kind::Resident(_)
            | resident::Kind::Accounted(_)
            | resident::Kind::Provided(_)
            | resident::Kind::Fixed(_) => return Ok(None),
        };
        Ok(Some(Shared {
            owner,
            bytes: raw::Extent::from_bytes(self.proof),
        }))
    }
}

impl<O: buffer::raw::Retain> buffer::View<'_, Shared<O>> {
    pub(in crate::buffer) fn try_clone(&self) -> Result<Shared<O>, rc::Error> {
        Ok(Shared {
            owner: self.source.owner.try_retain()?,
            bytes: raw::Extent::from_bytes(self.proof),
        })
    }
}

impl<'d> buffer::raw::Input<&mut Shared<resident::State<'d>>, ops::Range<usize>> {
    pub fn try_project(self) -> Result<Option<NonEmpty<Shared<resident::State<'d>>>>, rc::Error> {
        let (source, range) = self.as_parts();
        if range.start == range.end {
            return Ok(None);
        }
        let view = buffer::View {
            source: &**source,
            proof: self.as_ref(),
        };
        Ok(Some(NonEmpty(view.try_clone()?)))
    }
}

/// Failure to represent or allocate one storage owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocError<E = convert::Infallible> {
    Capacity(consume::Error),
    Alloc(alloc::Error<E>),
}

impl<E> From<alloc::Error<E>> for AllocError<E> {
    fn from(error: alloc::Error<E>) -> Self {
        Self::Alloc(error)
    }
}

impl<E> From<Exhausted> for AllocError<E> {
    fn from(error: Exhausted) -> Self {
        Self::Alloc(alloc::Error::Allocation(error))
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
    Storage(AllocError),
    /// The encoder returned an error.
    Build(E),
    /// The encoder completed without initializing the exact span.
    Length(consume::Error),
}

const _: () = assert!(size_of::<BuildError<consume::Error>>() == 3 * size_of::<usize>());

impl<E> From<AllocError> for BuildError<E> {
    fn from(error: AllocError) -> Self {
        Self::Storage(error)
    }
}

impl<O> Shared<O> {
    pub(in crate::buffer) const fn empty(owner: O) -> Self {
        Self {
            owner,
            bytes: raw::Extent::EMPTY,
        }
    }

    pub(in crate::buffer) const fn owner(&self) -> &O {
        &self.owner
    }

    pub(in crate::buffer) fn into_owner(self) -> O {
        self.owner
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
            bytes: raw::Extent(self.bytes.0),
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

impl<O: range::End> Shared<O> {
    pub fn project(
        self,
        visible: ops::Range<usize>,
    ) -> Result<Self, crate::mem::Rejected<Self, range::Error>> {
        buffer::raw::Store::try_project(self, visible)
    }
}

impl<O: range::Empty> Shared<O> {
    pub const fn new() -> Self {
        Self::empty(O::EMPTY)
    }
}

impl<'d, L: provided::raw::Layout> Shared<provided::raw::Owner<'d, provided::raw::Open, L>> {
    pub fn bill<A: provided::raw::Bill>(self) -> Shared<provided::raw::Owner<'d, A, L>> {
        Shared {
            owner: self.owner.bill(),
            bytes: self.bytes,
        }
    }
}

impl<'d, A: provided::raw::Bill, L: provided::raw::Layout> Shared<provided::raw::Owner<'d, A, L>> {
    /// Checks admission against this source's exact budget lifetime.
    pub fn try_account(
        &self,
        budget: resident::Budget<'d, A::Payer>,
    ) -> Result<
        Shared<Option<crate::mem::raw::Owner<provided::raw::Registration<'d, L>>>>,
        account::Cause,
    > {
        provided::raw::Slice::from_view(buffer::View::new(self)).try_account(budget)
    }

    pub fn try_get(
        &self,
        range: ops::Range<usize>,
        budget: resident::Budget<'d, A::Payer>,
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

impl Shared<resident::State<'_>> {
    /// Transfers independent backing or a uniquely owned resident allocation.
    /// Resident transfers refund their domain charge without changing the range.
    /// A backing that cannot become independent is returned unchanged.
    pub fn try_owned(self) -> Result<Shared, Self> {
        let Self {
            owner: resident::State(resident::Kind::Resident(owner)),
            bytes,
        } = self
        else {
            return self.try_detach();
        };
        match buffer::raw::Header::try_own(owner) {
            Ok(owner) => Ok(Shared {
                owner: Some(raw::Tag::allocation(owner)),
                bytes,
            }),
            Err(owner) => Err(Self {
                owner: resident::State(resident::Kind::Resident(owner)),
                bytes,
            }),
        }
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

impl Shared<hold::Owner<'_>> {
    pub const EMPTY: Self = Shared::empty(hold::Owner(hold::Backing::Shared(resident::State(
        resident::Kind::Slice,
    ))));
}

impl<'d> TryFrom<Shared<resident::State<'d>>> for Shared {
    type Error = Rejected<Shared<resident::State<'d>>, AllocError>;

    fn try_from(source: Shared<resident::State<'d>>) -> Result<Self, Self::Error> {
        source.try_owned().or_else(|source| {
            Self::try_copy(source.as_ref()).map_err(|cause| Rejected::new(source, cause))
        })
    }
}

impl<O: range::Empty> Default for Shared<O> {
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
        raw::Tag::try_vec(source)
    }
}

impl From<Shared<crate::mem::raw::Owner<buffer::raw::Header<()>>>> for Shared {
    fn from(region: Shared<crate::mem::raw::Owner<buffer::raw::Header<()>>>) -> Self {
        Self {
            owner: Some(raw::Tag::allocation(region.owner)),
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
            owner: region.owner.map(raw::Tag::pool),
            bytes: region.bytes,
        }
    }
}

impl<'a: 'd, 'd> From<&'a [u8]> for Shared<resident::State<'d>> {
    fn from(bytes: &'a [u8]) -> Self {
        Self {
            owner: resident::State(resident::Kind::Slice),
            bytes: raw::Extent::from_bytes(bytes),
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
        sealed::share(owner).map(Into::into).unwrap_or_default()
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
        let bytes = raw::Extent::from_bytes(value.as_ref());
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

impl<O> bytes::TryRetain for Shared<O>
where
    Self: bytes::Retain + Into<Shared>,
{
    fn try_retain(self) -> Result<Shared, AllocError> {
        Ok(self.into())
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
