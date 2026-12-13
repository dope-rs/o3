use crate::depot;

pub(super) mod rows;

pub(super) fn inserted<L: depot::raw::Link, O>(
    proof: super::Insertion<O, L::Item>,
) -> (O, L, bool) {
    let (owner, item, previous) = proof.into_inner();
    (owner, L::some(item), previous.is_none())
}
