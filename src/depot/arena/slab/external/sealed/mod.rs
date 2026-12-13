use crate::depot::{
    self,
    arena::slab::{entries::Allocated, external::shared},
    index::Initialized,
};
use crate::mem::slot;

pub(super) mod anchors;
pub(super) mod entries;
pub(super) mod position;

type Placed<'p, T, B> = slot::Occupied<'p, T, B, slot::Bare, slot::raw::Guard<'p, T>>;
type Slot<'a, T, G, Tag> =
    depot::raw::Proof<(&'a shared::Storage<T, G, Tag>, u32), Initialized<Allocated>>;
