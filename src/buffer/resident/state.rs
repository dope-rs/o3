use std::ptr;
use storage::provided;

use crate::{
    buffer,
    buffer::{pool, pool::owners, resident, storage, storage::range},
    mem::rc,
};

/// Provenance of one immutable extent; constructors remain inside buffer.
#[derive(Debug)]
#[repr(transparent)]
pub struct State<'d>(pub(in crate::buffer) Kind<'d>);

#[derive(Debug)]
#[repr(usize)]
pub(in crate::buffer) enum Kind<'d> {
    Slice,
    Owned(storage::raw::Tag),
    Static,
    Resident(crate::mem::raw::Owner<buffer::raw::Header<resident::Budget<'d>>>),
    Accounted(crate::mem::raw::Owner<owners::Account<'d>>),
    Provided(crate::mem::raw::Owner<provided::raw::Registration<'d>>),
    Fixed(crate::mem::raw::Owner<provided::raw::Registration<'d, ()>>),
}

impl range::Empty for State<'_> {
    const EMPTY: Self = Self(Kind::Slice);
}

impl buffer::Residency for State<'_> {
    fn resident(&self) -> usize {
        match &self.0 {
            Kind::Slice | Kind::Static => 0,
            Kind::Owned(owner) => owner.bytes(),
            Kind::Resident(owner) => owner.get().capacity().get() as usize,
            Kind::Accounted(owner) => owner.get().bytes(),
            Kind::Provided(owner) => provided::raw::Registration::resident(owner),
            Kind::Fixed(owner) => provided::raw::Registration::resident(owner),
        }
    }
}

// SAFETY: every variant retains the same backing identity and original domain.
unsafe impl buffer::raw::Retain for State<'_> {
    fn try_retain(&self) -> Result<Self, rc::Error> {
        Ok(Self(match &self.0 {
            Kind::Slice => Kind::Slice,
            Kind::Owned(owner) => Kind::Owned(owner.try_retain()?),
            Kind::Static => Kind::Static,
            Kind::Resident(owner) => Kind::Resident(owner.try_retain()?),
            Kind::Accounted(owner) => Kind::Accounted(owner.try_retain()?),
            Kind::Provided(owner) => Kind::Provided(owner.try_retain()?),
            Kind::Fixed(owner) => Kind::Fixed(owner.try_retain()?),
        }))
    }
}

impl<'d> State<'d> {
    pub(in crate::buffer) fn registration(&self) -> Option<ptr::NonNull<()>> {
        Some(match &self.0 {
            Kind::Slice | Kind::Static => return None,
            Kind::Owned(owner) => owner.untag(),
            Kind::Resident(owner) => owner.as_ptr().cast(),
            Kind::Accounted(owner) => owner.as_ptr().cast(),
            Kind::Provided(owner) => owner.as_ptr().cast(),
            Kind::Fixed(owner) => owner.as_ptr().cast(),
        })
    }
}
const _: () = assert!(size_of::<State<'static>>() == 2 * size_of::<usize>());

impl<'d> From<crate::mem::raw::Owner<provided::raw::Registration<'d>>> for Kind<'d> {
    fn from(owner: crate::mem::raw::Owner<provided::raw::Registration<'d>>) -> Self {
        Self::Provided(owner)
    }
}
impl<'d> From<crate::mem::raw::Owner<provided::raw::Registration<'d, ()>>> for Kind<'d> {
    fn from(owner: crate::mem::raw::Owner<provided::raw::Registration<'d, ()>>) -> Self {
        Self::Fixed(owner)
    }
}

/// Transfers the owner of the same initialized extent.
pub(in crate::buffer) trait Backing<'d>: Into<Kind<'d>> {
    fn payer(&self) -> Option<resident::Budget<'d>> {
        None
    }

    fn additional(&self, budget: resident::Budget<'d>, bytes: usize) -> usize {
        match self.payer() {
            Some(payer) if ptr::eq(payer.core(), budget.core()) => 0,
            _ => bytes,
        }
    }
}

impl From<Option<storage::raw::Tag>> for Kind<'_> {
    fn from(owner: Option<storage::raw::Tag>) -> Self {
        owner.map_or(Self::Static, Self::Owned)
    }
}

impl<'d> Backing<'d> for Option<storage::raw::Tag> {}

impl<'d> From<crate::mem::raw::Owner<buffer::raw::Header<resident::Budget<'d>>>> for Kind<'d> {
    fn from(owner: crate::mem::raw::Owner<buffer::raw::Header<resident::Budget<'d>>>) -> Self {
        Self::Resident(owner)
    }
}

impl<'d> Backing<'d> for crate::mem::raw::Owner<buffer::raw::Header<resident::Budget<'d>>> {
    fn payer(&self) -> Option<resident::Budget<'d>> {
        Some(self.get().seed())
    }
}

impl<L> From<Option<owners::Edge<owners::Plain<L>, pool::Borrowed<'_>>>> for Kind<'_>
where
    owners::Plain<L>: buffer::raw::Backing,
{
    fn from(owner: Option<owners::Edge<owners::Plain<L>, pool::Borrowed<'_>>>) -> Self {
        match owner {
            Some(owner) => Self::Owned(storage::raw::Tag::pool(owner)),
            None => Self::Static,
        }
    }
}

impl<'d, L> Backing<'d> for Option<owners::Edge<owners::Plain<L>, pool::Borrowed<'_>>> where
    owners::Plain<L>: buffer::raw::Backing
{
}

impl<'d, L: provided::raw::Layout>
    From<Option<crate::mem::raw::Owner<provided::raw::Registration<'d, L>>>> for Kind<'d>
where
    Kind<'d>: From<crate::mem::raw::Owner<provided::raw::Registration<'d, L>>>,
{
    fn from(owner: Option<crate::mem::raw::Owner<provided::raw::Registration<'d, L>>>) -> Self {
        match owner {
            Some(owner) => owner.into(),
            None => Self::Slice,
        }
    }
}

impl<'d, L: provided::raw::Layout> Backing<'d>
    for Option<crate::mem::raw::Owner<provided::raw::Registration<'d, L>>>
where
    Kind<'d>: From<crate::mem::raw::Owner<provided::raw::Registration<'d, L>>>,
{
    fn payer(&self) -> Option<resident::Budget<'d>> {
        self.as_ref().map(provided::raw::Registration::payer)
    }
}
