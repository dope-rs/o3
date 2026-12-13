use std::{ops::ControlFlow, ptr};

use crate::{
    buffer::{
        self,
        hold::{self, limits},
        pool::owners,
        resident::{self, staging, staging::State},
        storage,
    },
    mem::{self, Rejected, slot},
};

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
unsafe impl<'d, P: resident::Payer> hold::raw::Retain<'d> for staging::Buf<'d, P> {
    type Payer = P;

    fn try_retain<
        'p,
        T: From<storage::Shared<hold::Owner<'d>>> + From<storage::Owned<resident::Budget<'d>>>,
        B,
    >(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, P>,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<slot::Occupied<'p, T, B>, hold::Error> {
        match try_owner(&view, budget, ())? {
            Some(owner) => Ok(out.insert(T::from(owner))),
            None => Self::try_copy(view, budget, out),
        }
    }

    fn try_share<'p, T: From<storage::Shared<hold::Owner<'d>>>, B>(
        view: buffer::View<'_, Self>,
        budget: resident::Budget<'d, P>,
        limit: limits::Bound,
        out: slot::Vacant<'p, T, B>,
    ) -> Result<
        ControlFlow<slot::Vacant<'p, T, B>, slot::Occupied<'p, T, B>>,
        Rejected<slot::Vacant<'p, T, B>, hold::Error>,
    > {
        match try_owner(&view, budget, limit) {
            Ok(Some(owner)) => Ok(ControlFlow::Continue(out.insert(T::from(owner)))),
            Ok(None) => Ok(ControlFlow::Break(out)),
            Err(error) => Err(Rejected::new(out, hold::Error::Resident(error))),
        }
    }
}

fn try_owner<'d, P, A: resident::Admission>(
    plan: &buffer::View<'_, staging::Buf<'d, P>>,
    budget: resident::Budget<'d, P>,
    gate: A,
) -> Result<Option<storage::Shared<hold::Owner<'d>>>, resident::AllocError> {
    use buffer::raw::Retain as _;

    let budget = budget.any();
    let owner = match (!plan.is_empty()).then_some(plan.source.backing()) {
        None | Some(State::Empty | State::Cold(_)) => {
            return Ok(Some(storage::Shared::<hold::Owner<'d>>::EMPTY));
        }
        Some(State::Warm(cursor) | State::Accounted(cursor)) => {
            let Some(owner) = owners::Account::try_bind(cursor, budget, gate)? else {
                return Ok(None);
            };
            resident::Kind::Accounted(owner)
        }
        Some(State::Local(state)) => {
            let extra = if ptr::eq(state.buf.seed().core(), budget.core()) {
                0
            } else {
                state.capacity().get() as usize
            };
            if gate.check(budget, extra).is_break() {
                return Ok(None);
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
    Ok(Some(unsafe {
        storage::raw::Extent::from_bytes(plan.as_slice()).bind(owner)
    }))
}
