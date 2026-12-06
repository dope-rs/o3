use crate::depot;

pub(super) fn inserted<L: depot::raw::Link, O, const FRONT: bool>(
    proof: super::Insertion<O, L::Item, FRONT>,
) -> (O, L, bool) {
    let (owner, item, previous) = proof.into_inner();
    // SAFETY: Insert retains the live item in its exact link domain until publication.
    (owner, unsafe { L::some(item) }, previous.is_none())
}
