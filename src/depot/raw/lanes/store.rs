use crate::depot::queue::indexed::lanes;

/// Co-located initialized hooks and phase-controlled affine payloads.
/// # Safety
/// Hooks match nodes; linked hooks own initialized payloads, and entries exclude mutation.
pub(in crate::depot) unsafe trait LaneStore:
    crate::depot::raw::TagStore
{
    type Item;
    fn nodes(&self) -> &[lanes::Value<Self::Item>];
}
