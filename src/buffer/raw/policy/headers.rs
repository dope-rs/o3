use std::{mem::MaybeUninit, ptr};

use crate::buffer::{
    self, hold,
    pool::owners,
    resident,
    resident::{staging, staging::State},
    storage,
};

use crate::mem;

// SAFETY: the staging count belongs to this exact boxed state.
unsafe impl mem::raw::Edge for staging::Header<'_> {
    fn count(&self) -> &mem::raw::Count {
        &self.refs
    }
}

// SAFETY: the staging state was allocated as one Box and retains its counted edges.
unsafe impl mem::raw::Target for staging::Header<'_> {
    unsafe fn destroy(pointer: ptr::NonNull<Self>) {
        // SAFETY: the terminal edge transfers the exact initialized Box exclusively.
        drop(unsafe { Box::from_raw(pointer.as_ptr()) });
    }
}

// SAFETY: This immutable view retains the same backing range or copies its exact bytes.
// Successful retention writes the original place once; decline and errors leave it untouched.
unsafe impl<'d> hold::raw::Retain<'d> for staging::Buf<'d> {
    fn try_retain<
        T: From<storage::Shared<hold::Owner<'d>>> + From<storage::Owned<resident::Budget<'d>>>,
    >(
        view: buffer::View<'_, Self>,
        budget: &resident::Budget<'d>,
        place: &mut MaybeUninit<T>,
    ) -> Result<(), hold::Error> {
        if try_owner(&view, budget, (), place)? {
            return Ok(());
        }
        Self::try_copy(view, budget, place)
    }

    fn try_share<T: From<storage::Shared<hold::Owner<'d>>>>(
        view: buffer::View<'_, Self>,
        budget: &resident::Budget<'d>,
        limit: usize,
        place: &mut MaybeUninit<T>,
    ) -> Result<bool, hold::Error> {
        Ok(try_owner(&view, budget, resident::Cap(limit), place)?)
    }
}

fn try_owner<'d, A: resident::Admission, T: From<storage::Shared<hold::Owner<'d>>>>(
    plan: &buffer::View<'_, staging::Buf<'d>>,
    budget: &resident::Budget<'d>,
    gate: A,
    place: &mut MaybeUninit<T>,
) -> Result<bool, resident::AllocError> {
    use buffer::raw::Retain as _;
    use resident::Backing as _;

    let owner = match (!plan.is_empty()).then_some(plan.source.backing()) {
        None | Some(State::Empty | State::Cold(_)) => {
            place.write(T::from(storage::Shared::<hold::Owner<'d>>::EMPTY));
            return Ok(true);
        }
        Some(State::Warm(cursor) | State::Accounted(cursor)) => {
            let Some(owner) = owners::Account::try_bind(cursor, budget, gate)? else {
                return Ok(false);
            };
            resident::Kind::Accounted(owner)
        }
        Some(State::Local(state)) => {
            let extra = state
                .buf
                .additional(*budget, state.capacity().get() as usize);
            if gate.check(*budget, extra).is_break() {
                return Ok(false);
            }
            let owner = state
                .buf
                .try_retain()
                .map_err(resident::AllocError::Retain)?;
            resident::Kind::Resident(owner)
        }
    };
    let owner = hold::Owner(hold::Backing::Shared(resident::State(owner)));
    // SAFETY: the admitted owner retains this exact initialized selection.
    let owner = unsafe { storage::raw::Extent::from_bytes(plan.as_slice()).bind(owner) };
    place.write(T::from(owner));
    Ok(true)
}
