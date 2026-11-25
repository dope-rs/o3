use std::{convert::Infallible, mem::ManuallyDrop, num::NonZero, ptr};

use crate::{
    alloc,
    buffer::{self, resident, segments, storage},
    mem::{raw::Edge as _, rc},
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
/// have the supplied total length and exactly the supplied count.
pub(super) unsafe fn collect<'d, N: buffer::raw::Length>(
    owner: &storage::Shared,
    origin: &[u8],
    ranges: &[(N, N)],
    count: segments::Count,
    len: usize,
) -> Result<segments::Shape<resident::Shared<'d>>, Error> {
    let bytes = |&(start, end): &(N, N)| {
        // SAFETY: the admitted range is nonempty and lies in this source's visible extent.
        unsafe { origin.get_unchecked(start.into_usize()..end.into_usize()) }
    };
    let count = count.into_raw();
    match count {
        0 => return Ok(segments::Shape::Empty),
        1 => {
            // SAFETY: the admitted count is exactly the unchanged slice length.
            let one = unsafe { &*ranges.as_ptr() };
            let part = unsafe { owner.try_view(bytes(one)) }
                .map_err(|error| Error::Retain { index: 0, error })?;
            return Ok(segments::Shape::One(unsafe {
                storage::NonEmpty::assume(part.into())
            }));
        }
        _ => {}
    }
    let added = buffer::Residency::resident(owner);
    let Some(resident) = (count as usize).checked_mul(added) else {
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
    let count = unsafe { NonZero::new_unchecked(count) };
    let totals = segments::Totals {
        count,
        len,
        resident,
    };
    let exact = segments::Exact::try_with_totals(&totals).map_err(Error::Metadata)?;
    if let Some(tag) = owner.owner() {
        // SAFETY: owner keeps this count live. The collector below consumes every new edge.
        unsafe { tag.count().try_add(count) }.map_err(|current| Error::Retain {
            index: (u32::MAX - current) as usize,
            error: rc::Error::Exhausted,
        })?;
    }
    // SAFETY: the original stays live; this template distributes the admitted edges
    // and never releases a separate one. All ranges have this same backing kind.
    let source = ManuallyDrop::new(resident::Shared::from(unsafe { ptr::read(owner) }));
    let mut owners = (0..count.get()).map(|index| {
        // SAFETY: this exact admitted count bounds every index into the unchanged ranges.
        let range = unsafe { &*ranges.as_ptr().add(index as usize) };
        // SAFETY: each nonempty range receives one admitted edge of this exact backing.
        let part = unsafe { resident::Shared::assume(bytes(range), ptr::read(source.owner())) };
        Ok::<_, Infallible>(unsafe { storage::NonEmpty::assume(part) })
    });
    // SAFETY: this infallible iterator initializes all admitted owners in the reserved pool.
    let Ok(parts) = unsafe { exact.try_collect_from(&mut owners) };
    Ok(segments::Shape::Many(parts))
}

const _: () = assert!(size_of::<Error>() <= 3 * size_of::<usize>());
