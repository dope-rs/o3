use std::ptr;
use storage::provided;

use crate::{
    buffer,
    buffer::{pool::owners, resident, storage, storage::regions},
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
    Owned(regions::Tag),
    Static,
    Resident(crate::buffer::raw::Rc<resident::Budget<'d>>),
    Accounted(owners::Registered<'d>),
    Provided(provided::Account<'d>),
    Fixed(provided::Account<'d, ()>),
}

impl regions::Empty for State<'_> {
    const EMPTY: Self = Self(Kind::Slice);
}

impl buffer::Residency for State<'_> {
    #[inline]
    fn resident(&self) -> usize {
        match &self.0 {
            Kind::Slice | Kind::Static => 0,
            Kind::Owned(owner) => owner.bytes(),
            Kind::Resident(owner) => owner.capacity().get() as usize,
            Kind::Accounted(owner) => owner.get().bytes(),
            Kind::Provided(owner) => owner.get().resident(),
            Kind::Fixed(owner) => owner.get().resident(),
        }
    }
}

// SAFETY: every variant retains the same backing identity and original domain.
unsafe impl buffer::raw::Retain for State<'_> {
    #[inline]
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
    #[inline]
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

impl<'d> From<provided::Account<'d>> for Kind<'d> {
    fn from(owner: provided::Account<'d>) -> Self {
        Self::Provided(owner)
    }
}
impl<'d> From<provided::Account<'d, ()>> for Kind<'d> {
    fn from(owner: provided::Account<'d, ()>) -> Self {
        Self::Fixed(owner)
    }
}
