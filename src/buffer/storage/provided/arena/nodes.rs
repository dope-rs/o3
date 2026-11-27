use crate::buffer::storage::provided::arena;

/// Affine ownership of one slot in its retained phase.
pub(in crate::buffer::storage::provided) struct Node<'d, L: arena::Layout, const READY: bool> {
    pub(super) entry: arena::Link<'d, L>,
}

pub(in crate::buffer::storage::provided) type Empty<'d, L> = Node<'d, L, false>;
pub(in crate::buffer::storage::provided) type Ready<'d, L> = Node<'d, L, true>;
