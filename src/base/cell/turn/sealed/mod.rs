use std::{pin::Pin, ptr::NonNull};

use crate::base::cell::turn::{Body, Family, Owner, Publisher, Slot};

pub(super) mod access;

pub trait Sealed {}

impl<C: Family, I, F> Sealed for Owner<C, I, F> {}

pub(super) fn project<C: Family, I: FnOnce(NonNull<Slot>) -> F, F>(
    owner: Pin<&mut Owner<C, I, F>>,
) -> Option<(Pin<&mut F>, Publisher<'_, C>)> {
    // SAFETY: Move only the unpinned initializer. The pair is split once before
    // installing the future and subsequently accessed only by shared projection.
    let owner = unsafe { owner.get_unchecked_mut() };
    let driver = match &mut owner.body {
        Body::Start(start) => {
            let init = start.take()?;
            let (access, driver) = owner.pair.split();
            owner.body = Body::Running(init(access.slot));
            driver
        }
        Body::Running(_) => Publisher(&owner.pair),
    };
    let Body::Running(future) = &mut owner.body else {
        unreachable!("running")
    };
    // SAFETY: The pinned owner retires the running future in place.
    Some((unsafe { Pin::new_unchecked(future) }, driver))
}

pub(super) fn retire<C: Family, I, F>(owner: Pin<&mut Owner<C, I, F>>) {
    // SAFETY: Assignment destroys the pinned body in place before its slot.
    unsafe { owner.get_unchecked_mut() }.body = Body::Start(None);
}
