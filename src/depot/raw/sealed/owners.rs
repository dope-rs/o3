use crate::depot::{self, index::set};

/// A retained capability for one stationary set owner.
/// Projections are pure; every projection and move retains the same live owner, extent, and lifetime.
pub trait SetSource<Tag, Raw, const N: usize> {
    type Mode;

    fn planes(&self) -> &set::State<Tag, Raw, N, Self::Mode>;
}

impl<Tag, Raw, const N: usize, M> SetSource<Tag, Raw, N> for &set::State<Tag, Raw, N, M> {
    type Mode = M;

    fn planes(&self) -> &set::State<Tag, Raw, N, M> {
        self
    }
}

impl<Tag, Raw, const N: usize> SetSource<Tag, Raw, N> for &mut set::State<Tag, Raw, N> {
    type Mode = set::Planar;

    fn planes(&self) -> &set::State<Tag, Raw, N> {
        self
    }
}

pub trait EndsPop<L: depot::raw::Link> {
    /// # Safety
    /// `next` is the stored successor of the just-detached current front.
    unsafe fn advance(self, next: L);
}
