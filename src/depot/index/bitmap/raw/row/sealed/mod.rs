use std::{marker, num::NonZero};

use crate::{
    base::num,
    depot::{
        self, Bounds,
        capacity::Physical,
        index::{self, bitmap, set},
    },
};

mod level;
use level::{Leaf, Level, Position};

/// One checked position retaining its original source owner.
pub struct Row<S, P = (), M = (), W = usize> {
    phase: Phase<M, W>,
    plane: P,
    source: S,
    index: NonZero<u32>,
}

impl<S: Copy, W> Clone for Row<S, (), (), W> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S: Copy, W> Copy for Row<S, (), (), W> {}

// SAFETY: projection retains the initialized row's exact set, domain and borrow.
unsafe impl<Tag, Raw: num::raw::Word, const N: usize> depot::raw::Project<index::Ordinal<Tag, Raw>>
    for &set::State<Tag, Raw, N>
{
    type Output = set::Entry<Self, Tag, Raw, N>;

    fn project(
        live: depot::raw::Proof<(Self, index::Ordinal<Tag, Raw>), index::Initialized<()>>,
    ) -> Self::Output {
        let (source, index) = live.into_inner();
        let row = Position(set::Planes::new(source), index.offset()).row();
        set::Entry { row }
    }
}

impl<W: bitmap::Width, S: bitmap::raw::Words<W>> Row<S, (), (), W> {
    /// Projects an admitted one-based row position in its exact source domain.
    /// This retains a physical bound, without claiming current membership.
    pub fn from_source(source: depot::raw::Proof<(S, NonZero<u32>), Physical>) -> Self {
        let (source, index) = source.into_inner();
        Self::new(source, (), index)
    }

    pub fn try_new(source: S, index: usize) -> Result<Self, Bounds> {
        let capacity = source.shape().bits();
        if index >= capacity {
            return Err(Bounds { index, capacity });
        }
        Ok(Position(source, index).row())
    }

    pub(in crate::depot::index::bitmap) fn find(
        source: S,
        plane: S::Plane,
        start: usize,
    ) -> Option<Self> {
        let bits = source.shape().bits();
        if start >= bits {
            return None;
        }
        let level = Level {
            words: source.words(plane),
            bits,
        };
        let index = Position(level, start).find::<false>()?;
        Some(Self::new(source, (), index))
    }
}

impl<W: bitmap::Width, S: bitmap::raw::Words<W, Size = NonZero<u32>>> Row<S, (), (), W> {
    /// Selects the requested row, saturating at this nonempty source's final row.
    pub fn clamp(source: S, index: usize) -> Self {
        let capacity = source.shape().bits;
        let index = index.min(capacity.get() as usize - 1);
        Position(source, index).row()
    }
}

// SAFETY: the shared reference retains its source's exact stationary words and checked position.
unsafe impl<W: bitmap::Width, R: bitmap::raw::Reference> bitmap::raw::Words<W> for R
where
    R::Target: bitmap::raw::Words<W> + Sized,
{
    type Plane = <R::Target as bitmap::raw::Words<W>>::Plane;
    type Size = <R::Target as bitmap::raw::Words<W>>::Size;

    fn shape(&self) -> bitmap::Shape<Self::Size, W> {
        R::Target::shape(self)
    }

    fn words(&self, plane: Self::Plane) -> &[bitmap::Word<W>] {
        R::Target::words(self, plane)
    }

    fn row(entry: Row<&Self, (), (), W>, plane: Self::Plane) -> &[bitmap::Word<W>] {
        R::Target::row(Row::new(entry.source, (), entry.index), plane)
    }
}

impl<W: bitmap::Width, S: bitmap::raw::Words<W>, P, M> Row<S, P, M, W> {
    pub(in crate::depot) const fn plane(&self) -> P
    where
        P: Copy,
    {
        self.plane
    }

    pub const fn index(&self) -> usize {
        self.index.get() as usize - 1
    }

    fn leaf(&self, plane: S::Plane) -> (&[bitmap::Word<W>], usize, &bitmap::Word<W>) {
        let index = self.index();
        let words = S::row(Row::new(&self.source, (), self.index), plane);
        // SAFETY: this row retains the checked position in its exact plane.
        let word = unsafe { words.get_unchecked(index / W::BITS as usize) };
        (words, index, word)
    }

    pub fn contains(&self, plane: S::Plane) -> bool {
        let (_, index, word) = self.leaf(plane);
        word.get() & (1usize << (index % W::BITS as usize)) != 0
    }
}

impl<W: bitmap::Width, S: bitmap::raw::Words<W>, P> Row<S, P, (), W> {
    pub const fn source(&self) -> &S {
        &self.source
    }

    pub fn update<const SET: bool>(&self, plane: S::Plane) {
        let (words, index, word) = self.leaf(plane);
        let level = Level {
            words,
            bits: self.source.shape().bits(),
        };
        Leaf(&level, index, word, word.value.get()).write::<SET>();
    }
}

impl<S, P, M, W> Row<S, P, M, W> {
    fn new(source: S, plane: P, index: NonZero<u32>) -> Self {
        Self {
            source,
            index,
            plane,
            phase: marker::PhantomData,
        }
    }

    /// The compact one-based position retained by this row's source proof.
    pub const fn position(&self) -> NonZero<u32> {
        self.index
    }
}

impl<S, P, W> Row<S, P, (), W> {
    pub(in crate::depot::index) fn into_plain(self) -> Row<S, (), (), W> {
        Row::new(self.source, (), self.index)
    }
}

type Phase<M, W> = marker::PhantomData<fn(M, W) -> (M, W)>;

const _: () = {
    assert!(size_of::<Row<&()>>() == 2 * size_of::<usize>());
    assert!(size_of::<Option<Row<&()>>>() == size_of::<Row<&()>>());
};

impl<S, Tag, Raw, const N: usize> Row<set::Planes<S, index::Domain<Tag, Raw>, N>, set::Id<N>>
where
    S: depot::raw::SetSource<Tag, Raw, N>,
{
    pub(in crate::depot::index) fn take(
        source: set::Planes<S, index::Domain<Tag, Raw>, N>,
        plane: set::Id<N>,
        start: Option<usize>,
    ) -> Option<Self> {
        let (words, bits, cursor) = source.front(plane)?;
        let start = match start {
            Some(start) => start % bits,
            None => cursor.get(),
        };
        let bits = bits.get();
        let index = Position(Level { words, bits }, start).pop()?;
        let next = index.get() as usize;
        cursor.set(if next == bits { 0 } else { next });
        Some(Self::new(source, plane, index))
    }
}

impl<W: bitmap::Width, S: bitmap::raw::Words<W>> Row<S, S::Plane, bitmap::raw::Removed, W> {
    pub(in crate::depot::index::bitmap) fn pop_from(
        source: S,
        plane: S::Plane,
        start: usize,
    ) -> Option<Self> {
        let bits = source.shape().bits();
        let start = start % NonZero::new(bits)?;
        let words = source.words(plane);
        let index = Position(Level { words, bits }, start).pop()?;
        Some(Self::new(source, plane, index))
    }
}
