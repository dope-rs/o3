use std::num::NonZero;

use crate::{
    alloc,
    buffer::{self, hold::ranges::retain::Error, resident, segments::ranges, storage::Shared},
    mem::Rejected,
};

pub(super) fn view<'a, S: buffer::raw::Source + ?Sized, N: buffer::raw::Length>(
    super::Pick(source, (start, end)): super::Pick<&'a S, N>,
) -> buffer::View<'a, S> {
    unsafe { source.view(start.into_usize()..end.into_usize()) }
}

pub(super) fn project<N: buffer::raw::Length>(
    super::Pick(source, (start, end)): super::Pick<&mut Shared<resident::State<'_>>, N>,
) {
    buffer::raw::Store::project(unsafe {
        buffer::raw::Input::from_parts(source, start.into_usize()..end.into_usize())
    });
}

pub(super) fn try_borrow<'d, N: buffer::raw::Length>(
    set: &super::Set<'_, buffer::View<'_, Shared>, N>,
    count: NonZero<u32>,
) -> Result<ranges::Owned<'d>, Error> {
    let block = ranges::Header::allocate(count).map_err(Error::Metadata)?;
    let owner = set.source.try_clone().map_err(Error::Retain)?.into();
    // SAFETY: the retained owner has the same origin used to admit all ranges.
    Ok(unsafe { ranges::Owned::initialize(block, owner, set.ranges, count, set.len) })
}

pub(super) fn try_own<'d, N: buffer::raw::Length>(
    set: super::Set<'_, Shared<resident::State<'d>>, N>,
    count: NonZero<u32>,
) -> Result<ranges::Owned<'d>, Rejected<Shared<resident::State<'d>>, alloc::Error>> {
    // SAFETY: the source retains at least two admitted ranges and their exact sum.
    unsafe { ranges::Owned::try_new(set.source, set.ranges, count, set.len) }
}
