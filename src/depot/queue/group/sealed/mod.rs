pub(super) mod entry;
pub(super) mod fill;
pub(super) mod trees;

use crate::depot::{
    self,
    capacity::Count,
    queue::{
        group::{EntryTag, Front, Iter, Record, Row, Stored},
        indexed::slab,
        tagged,
    },
};

pub(super) fn front<'v, V, const N: usize>(selected: &'v Front<'_, V, N>) -> &'v Stored<V> {
    let pair = (&selected.ledger.entries, selected.entry.index());
    depot::raw::Project::project(unsafe { Row::initialized(pair) })
}

pub(super) fn linked<'v, V, const N: usize>(
    selected: &'v mut Front<'_, V, N>,
) -> slab::Slot<'v, Stored<V>, EntryTag, { u32::MAX }, tagged::raw::Hook, N, Count> {
    let pair = (&mut selected.ledger.entries, selected.entry.index());
    depot::raw::Project::project(unsafe { Row::initialized(pair) })
}

pub(super) fn unlink<'a, V, const N: usize>(selected: Front<'a, V, N>) -> Record<'a, V, N> {
    let Front {
        ledger,
        entry,
        lane,
    } = selected;
    let pair = (&mut ledger.entries, entry.index());
    let live = unsafe { Row::initialized(pair) };
    let mut slot = depot::raw::Project::project(live).detach();
    let links = &mut slot.as_mut().1;
    ledger
        .map
        .detach::<true>(&links.owner, lane, links.next.take());
    slot
}

pub(super) fn row<'a, V, const N: usize>(cursor: &Iter<'a, V, N>) -> Option<&'a Stored<V>> {
    let pair = (cursor.entries, cursor.next?.index());
    let live = unsafe { Row::initialized(pair) };
    Some(depot::raw::Project::project(live))
}
