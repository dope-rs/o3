use std::num::NonZero;

use crate::{
    alloc,
    buffer::{self, resident, segments, storage},
    mem::rc,
};

#[derive(Debug)]
/// Failure while retaining a completely validated compact range set.
pub enum Error {
    Metadata(alloc::Error),
    Retain {
        index: usize,
        error: rc::Error,
    },
    Resident {
        index: u32,
        current: usize,
        added: usize,
    },
}

/// # Safety
/// `origin` is the admitted view of `owner`. The nonempty ranges within it
/// have the supplied total length and their count fits u32.
pub(super) unsafe fn collect<'d, N: buffer::raw::Length>(
    owner: &storage::Shared,
    origin: &[u8],
    ranges: &[(N, N)],
    len: usize,
) -> Result<segments::Shape<resident::Shared<'d>>, Error> {
    let share = |(index, &(start, end)): (usize, &(N, N))| {
        // SAFETY: the admitted range is nonempty and borrows its original backing.
        let bytes = unsafe { origin.get_unchecked(start.into_usize()..end.into_usize()) };
        let retained =
            unsafe { owner.try_view(bytes) }.map_err(|error| Error::Retain { index, error })?;
        Ok(unsafe { storage::NonEmpty::assume(resident::Shared::from(retained)) })
    };
    match ranges {
        [] => return Ok(segments::Shape::Empty),
        [one] => return share((0, one)).map(segments::Shape::One),
        _ => {}
    }
    let added = buffer::Residency::resident(owner);
    let Some(resident) = ranges.len().checked_mul(added) else {
        // SAFETY: multiplication by zero cannot overflow.
        let added = unsafe { NonZero::new_unchecked(added) };
        let index = usize::MAX / added;
        return Err(Error::Resident {
            index: index as u32,
            current: index * added.get(),
            added: added.get(),
        });
    };
    // SAFETY: the Set admitted the count and the two smaller cases returned above.
    let count = unsafe { NonZero::new_unchecked(ranges.len() as u32) };
    let totals = segments::Totals {
        count,
        len,
        resident,
    };
    let exact = segments::Exact::try_with_totals(&totals).map_err(Error::Metadata)?;
    let mut owners = ranges.iter().enumerate().map(share);
    // SAFETY: share yields each admitted range in order and retains the same backing cost.
    unsafe { exact.try_collect_from(&mut owners) }.map(segments::Shape::Many)
}

const _: () = assert!(size_of::<Error>() <= 3 * size_of::<usize>());
