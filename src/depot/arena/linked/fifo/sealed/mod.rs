use crate::depot;

pub(super) mod rows;

pub(super) fn inserted<L: depot::raw::Link, O, const FRONT: bool>(
    proof: super::Insertion<O, L::Item, FRONT>,
) -> (O, L, bool) {
    let (owner, item, previous) = proof.into_inner();
    (owner, L::some(item), previous.is_none())
}
