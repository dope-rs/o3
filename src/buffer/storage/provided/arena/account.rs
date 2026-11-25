use storage::provided;

use crate::{
    buffer,
    buffer::{storage, storage::provided::arena},
    mem::raw,
};

/// One edge retaining its concrete initialized registration and scope.
pub type Account<'d> = raw::Owner<arena::entry::Registration<'d>>;

const _: () = assert!(size_of::<Account<'_>>() == size_of::<usize>());

impl buffer::Residency for Option<provided::Account<'_>> {
    fn resident(&self) -> usize {
        self.as_ref().map_or(0, |owner| *owner.charge().0)
    }
}
