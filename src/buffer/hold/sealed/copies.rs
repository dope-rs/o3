use crate::buffer::{self, resident, storage};

/// Copy authority for one retained-owner family.
#[derive(Debug)]
pub struct Retention<C: buffer::raw::Retained> {
    authority: C::Retention,
}

impl<C: buffer::raw::Retained> Default for Retention<C> {
    fn default() -> Self {
        Self {
            authority: C::Retention::default(),
        }
    }
}

impl<C: buffer::raw::Retained> Retention<C> {
    /// Copies bytes into this owner family, preserving its allocation authority.
    /// Empty input needs neither an authority nor an allocation.
    pub fn try_copy(&self, bytes: &[u8]) -> Result<C, CopyError> {
        let Some(source) = buffer::raw::Slices::try_new([bytes]).transpose() else {
            return Ok(C::EMPTY);
        };
        Ok(C::try_copy(source, &self.authority)?.into_storage())
    }

    pub(in crate::buffer) fn try_item(
        &self,
        source: buffer::raw::Slices<'_, 1>,
    ) -> Result<storage::NonEmpty<C>, CopyError> {
        C::try_copy(Ok(source), &self.authority)
    }
}

impl<'d> Retention<storage::Shared<resident::State<'d>>> {
    pub const fn bound(budget: resident::Budget<'d>) -> Self {
        Self {
            authority: Some(budget),
        }
    }

    pub fn budget(&self) -> Result<resident::Budget<'d>, resident::BindError> {
        self.authority.ok_or(resident::BindError::Unbound)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyError {
    Storage(storage::AllocError),
    Resident(resident::AllocError),
    Authority(resident::BindError),
}

const _: () = {
    assert!(size_of::<Retention<storage::Shared>>() == 0);
    assert!(
        size_of::<Retention<storage::Shared<resident::State<'static>>>>() == size_of::<usize>()
    );
};
