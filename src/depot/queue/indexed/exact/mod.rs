//! FIFO admission requiring one exact value per physical index.

use std::mem;

pub use bounds::Bounds;

use crate::depot::{index::Initialized, queue::indexed::fifo};

mod bounds;
mod sealed;
pub use sealed::entry::Entry;

const _: [(); 2 * mem::size_of::<usize>()] = [(); mem::size_of::<Entry<'_, u64>>()];
const _: [(); 2 * mem::size_of::<usize>()] = [(); mem::size_of::<Option<Entry<'_, u64>>>()];

/// The source context and FIFO loan retain one admitted identity.
type Admission<'a, T, I, C> =
    crate::depot::raw::Proof<((&'a mut fifo::List<T, I>, C), I), Initialized<()>>;
