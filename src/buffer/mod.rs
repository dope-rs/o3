use std::{cell::Cell, convert, num::NonZero, ops};

use storage::{inline, provided, range};

use crate::{
    base::Either,
    buffer::pool::owners,
    mem::{self, rc, slot},
};

pub mod raw;

pub mod bytes;
pub mod hold;
pub mod pool;
pub mod resident;
pub mod segments;
pub mod storage;
pub mod write;

type Accounted<'d, L = Cell<u32>> =
    storage::Shared<Option<mem::raw::Owner<provided::raw::Registration<'d, L>>>>;

/// A selected range retaining its immutable original source borrow.
#[must_use]
#[derive(Debug)]
#[repr(C)]
pub struct View<'source, S: ?Sized> {
    pub(in crate::buffer) source: &'source S,
    pub(in crate::buffer) proof: &'source [u8],
}

impl<S: ?Sized> Copy for View<'_, S> {}

impl<S: ?Sized> Clone for View<'_, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<'source, S: ?Sized> View<'source, S> {
    pub fn source(&self) -> &'source S {
        self.source
    }

    pub fn as_slice(&self) -> &'source [u8] {
        self.proof
    }

    pub fn is_empty(&self) -> bool {
        self.proof.is_empty()
    }

    pub fn len(&self) -> usize {
        self.proof.len()
    }

    pub fn get(&self, range: ops::Range<usize>) -> Option<View<'source, S>> {
        let bytes = self.proof.get(range)?;
        Some(View {
            source: self.source,
            proof: bytes,
        })
    }

    pub fn select(&self, bytes: &[u8]) -> Option<Self> {
        let offset = bytes
            .as_ptr()
            .addr()
            .wrapping_sub(self.proof.as_ptr().addr());
        let suffix = self.proof.get(offset..)?;
        Some(Self {
            source: self.source,
            proof: suffix.get(..bytes.len())?,
        })
    }

    pub fn try_get(&self, range: ops::Range<usize>) -> Result<Self, range::Error> {
        self.get(range.clone())
            .ok_or_else(|| range::Error::new(range, self.len()))
    }

    /// Borrows the complete initialized source without retaining or copying it.
    pub fn new(source: &'source S) -> Self
    where
        S: AsRef<[u8]>,
    {
        Self {
            source,
            proof: source.as_ref(),
        }
    }

    pub fn try_hold<'d, 'p, B>(
        self,
        budget: resident::Budget<'d, S::Payer>,
        policy: hold::Policy,
        out: slot::Vacant<'p, storage::Shared<resident::State<'d>>, B>,
    ) -> Result<slot::Occupied<'p, storage::Shared<resident::State<'d>>, B>, hold::Error>
    where
        S: hold::raw::Retain<'d>,
    {
        if NonZero::new(self.len()).is_some_and(|logical| policy.can_share(logical, &self)) {
            S::try_retain(self, budget, out)
        } else {
            S::try_copy(self, budget, out)
        }
    }
}

/// Payload backing capacity retained by this owner, excluding metadata and padding.
/// Borrowed and static bytes retain zero bytes.
pub trait Residency {
    fn resident(&self) -> usize;
}

impl<L, S> Residency for pool::Span<owners::Plain<L>, pool::Owned, S>
where
    owners::Plain<L>: crate::buffer::raw::Backing,
{
    fn resident(&self) -> usize {
        self.capacity().get() as usize
    }
}

impl Residency for Vec<u8> {
    fn resident(&self) -> usize {
        self.capacity()
    }
}

impl<const CAP: usize, L> Residency for inline::Bytes<CAP, L> {
    fn resident(&self) -> usize {
        CAP
    }
}

impl Residency for [u8] {
    fn resident(&self) -> usize {
        0
    }
}

impl Residency for &[u8] {
    /// A borrowed slice retains no complete backing allocation of its own.
    fn resident(&self) -> usize {
        0
    }
}

impl Residency for convert::Infallible {
    fn resident(&self) -> usize {
        match *self {}
    }
}

impl<L: Residency, R: Residency> Residency for Either<L, R> {
    fn resident(&self) -> usize {
        match self {
            Self::Left(bytes) => bytes.resident(),
            Self::Right(bytes) => bytes.resident(),
        }
    }
}

impl<H: hold::raw::Head> Residency for H
where
    H::First: Residency,
    H::Second: Residency,
{
    fn resident(&self) -> usize {
        match self.head() {
            None => 0,
            Some(Either::Left(first)) => first.resident(),
            Some(Either::Right(second)) => second.resident(),
        }
    }
}

impl<S: Residency + ?Sized> Residency for View<'_, S> {
    /// Backing capacity kept live by retaining this selection; zero when empty.
    fn resident(&self) -> usize {
        if self.is_empty() {
            0
        } else {
            self.source.resident()
        }
    }
}

const _: () = assert!(size_of::<View<'static, storage::Shared>>() == 3 * size_of::<usize>());

impl<S: ?Sized> AsRef<[u8]> for View<'_, S> {
    fn as_ref(&self) -> &[u8] {
        self.proof
    }
}

impl<'d, L: provided::raw::Layout>
    View<'_, storage::Shared<Option<crate::mem::raw::Owner<provided::raw::Registration<'d, L>>>>>
{
    /// Retains the proved extent using its existing registration, without admission.
    pub fn try_retain(
        self,
    ) -> Result<
        storage::Shared<Option<crate::mem::raw::Owner<provided::raw::Registration<'d, L>>>>,
        rc::Error,
    > {
        if self.is_empty() {
            return Ok(storage::Shared::<
                Option<crate::mem::raw::Owner<provided::raw::Registration<'d, L>>>,
            >::new());
        }
        self.try_clone()
    }
}
const _: () = {
    assert!(
        size_of::<
            storage::Shared<Option<crate::mem::raw::Owner<provided::raw::Registration<'static>>>>,
        >() == 3 * size_of::<usize>()
    );
    assert!(
        size_of::<
            Option<
                storage::Shared<
                    Option<crate::mem::raw::Owner<provided::raw::Registration<'static>>>,
                >,
            >,
        >() == 3 * size_of::<usize>()
    );
};

impl<S: raw::Retained> View<'_, S> {
    /// Retains this admitted range without allocating or copying.
    pub fn try_retain(self) -> Result<S, rc::Error> {
        match storage::NonEmpty::try_new(self) {
            Ok(view) => Ok(view.try_retain()?.into_storage()),
            Err(_) => Ok(S::EMPTY),
        }
    }
}
