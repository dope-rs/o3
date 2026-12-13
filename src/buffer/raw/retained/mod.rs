use std::fmt::Debug;

use crate::{
    buffer::{self, hold, resident, storage, write::consume},
    mem::rc,
};

mod sealed;
pub(super) use sealed::Sealed;

/// Retained bytes that narrow without copying their payload.
pub trait Retained:
    Sealed + buffer::raw::Source + buffer::raw::Store + consume::Consume + buffer::Residency
{
    type Retention: Default + Debug;

    const EMPTY: Self;

    fn try_copy(
        source: Result<buffer::raw::Slices<'_, 1>, consume::Error>,
        domain: &Self::Retention,
    ) -> Result<storage::NonEmpty<Self>, hold::CopyError>;

    /// Retains at most `limit` leading bytes without copying the payload.
    fn prefix(mut self, limit: usize) -> Self {
        buffer::raw::select_max::<false, _>(&mut self, limit);
        self
    }

    /// Splits off at most `limit` visible bytes without copying the payload.
    fn try_split(&mut self, limit: usize) -> Result<Option<storage::NonEmpty<Self>>, rc::Error> {
        let mut view = buffer::View::new(&*self);
        let end = view.len();
        if limit >= end {
            return Ok(None);
        }
        buffer::raw::Store::restrict(buffer::raw::Input {
            source: &mut view,
            proof: limit..end,
        });
        let tail = unsafe { buffer::raw::Source::nonempty(view) }.try_retain()?;
        Self::project(buffer::raw::Input {
            source: self,
            proof: 0..limit,
        });
        Ok(Some(tail))
    }
}

impl Retained for storage::Shared {
    type Retention = ();

    const EMPTY: Self = Self::new();

    fn try_copy(
        source: Result<buffer::raw::Slices<'_, 1>, consume::Error>,
        _: &Self::Retention,
    ) -> Result<storage::NonEmpty<Self>, hold::CopyError> {
        let source = source
            .map_err(storage::AllocError::Capacity)
            .map_err(hold::CopyError::Storage)?;
        source
            .try_init(())
            .map(storage::NonEmpty::from)
            .map_err(storage::AllocError::from)
            .map_err(hold::CopyError::Storage)
    }
}

impl<'d> Retained for storage::Shared<resident::State<'d>> {
    type Retention = Option<resident::Budget<'d>>;

    const EMPTY: Self = Self::new();

    fn try_copy(
        source: Result<buffer::raw::Slices<'_, 1>, consume::Error>,
        domain: &Self::Retention,
    ) -> Result<storage::NonEmpty<Self>, hold::CopyError> {
        let source = source
            .map_err(resident::AllocError::Capacity)
            .map_err(hold::CopyError::Resident)?;
        let budget = domain
            .as_ref()
            .ok_or(hold::CopyError::Authority(resident::BindError::Unbound))?;
        let owner = source
            .try_copy(*budget)
            .map_err(resident::AllocError::from)
            .map_err(hold::CopyError::Resident)?
            .into_shared();
        // SAFETY: the exact nonzero slice set initialized this complete charged owner.
        Ok(unsafe { buffer::raw::Source::nonempty(owner) })
    }
}
