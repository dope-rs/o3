use std::ops::ControlFlow;

use crate::{
    buffer::{
        self, Residency,
        hold::{self, Owner, limits},
        resident,
        storage::{self, Owned, Shared},
    },
    mem::slot,
};

/// # Safety
/// Preserve selected bytes for 'd: copy residency <= length, retained <= max(length, source residency).
/// Admit budget and limits before writing place once; failure or decline preserves source and writes nothing.
pub unsafe trait Retain<'d>: AsRef<[u8]> + Residency {
    type Payer;

    fn try_copy<'p, T: From<Owned<resident::Budget<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, Self::Payer>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, hold::Error> {
        storage::Owned::try_slice(budget.any(), view.as_slice(), out).map_err(hold::Error::Resident)
    }

    fn try_retain<'p, T: From<Shared<Owner<'d>>> + From<Owned<resident::Budget<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, Self::Payer>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, hold::Error> {
        Self::try_copy(view, budget, out)
    }

    fn try_share<'p, T: From<Shared<Owner<'d>>>, B>(
        _: buffer::View<'_, Self>,
        _: resident::Budget<'d, Self::Payer>,
        _: limits::Bound,
        out: slot::Vacant<'p, T, B>,
    ) -> super::Probe<'p, T, B> {
        Ok(ControlFlow::Break(out))
    }
}

pub(super) fn try_clone<'d, O>(
    view: buffer::View<'_, storage::Shared<Option<O>>>,
) -> Result<Shared<Owner<'d>>, hold::Error>
where
    Option<O>: buffer::raw::Retain + Residency + resident::Backing<'d>,
{
    if view.is_empty() {
        return Ok(Shared::<Owner<'d>>::EMPTY);
    }
    Ok(view
        .try_clone()
        .map_err(resident::AllocError::Retain)?
        .into())
}
