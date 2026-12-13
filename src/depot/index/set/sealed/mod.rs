use std::{cell, marker, num::NonZero, ops, slice};

pub(super) mod entry;
pub(super) mod records;

use crate::{
    alloc::{self, array},
    depot::index::{self, bitmap, set},
};

#[derive(Clone, Copy)]
pub(in crate::depot::index) struct Planes<S, D, const N: usize> {
    source: S,
    domain: marker::PhantomData<D>,
}

impl<Tag, Raw, const N: usize> Planes<bitmap::Shape, index::Domain<Tag, Raw>, N> {
    pub(in crate::depot::index::set) fn try_new(
        domain: index::Domain<Tag, Raw>,
    ) -> Result<Self, alloc::Overflow> {
        const { assert!(N != 0, "a planar set requires at least one plane") };
        let shape = bitmap::Shape::<u32>::new(domain.raw());
        if N > u32::MAX as usize || (shape.bits() != 0 && shape.words() > (usize::MAX - N) / N) {
            return Err(alloc::Overflow);
        }
        Ok(Self {
            source: shape,
            domain: marker::PhantomData,
        })
    }

    pub(in crate::depot::index::set) const fn shape(&self) -> bitmap::Shape {
        self.source
    }
}

// SAFETY: try_new validates the exact immutable packed cell count.
unsafe impl<D: Copy, const N: usize> alloc::raw::Extent for Planes<bitmap::Shape, D, N> {
    fn len(&self) -> usize {
        let shape = self.source;
        if shape.bits() == 0 {
            0
        } else {
            N + N * shape.words()
        }
    }
}

impl<Tag, Raw, const N: usize> Planes<bitmap::Shape, index::Domain<Tag, Raw>, N> {
    pub(in crate::depot::index::set) fn try_allocate(
        self,
        fill: [bitmap::Fill; N],
    ) -> Result<array::raw::Block<bitmap::Word, Self>, alloc::Error> {
        let shape = self.shape();
        let mut rows = array::raw::Fill::new(array::raw::Block::try_new(self, ())?);
        for _ in 0..N {
            rows = match rows.next() {
                ops::ControlFlow::Continue(vacant) => vacant.insert(bitmap::Word::zero()),
                ops::ControlFlow::Break(block) => return Ok(block),
            };
        }
        loop {
            for plane in fill {
                for word in shape.fill(plane) {
                    rows = match rows.next() {
                        ops::ControlFlow::Continue(vacant) => vacant.insert(word),
                        ops::ControlFlow::Break(block) => return Ok(block),
                    };
                }
            }
        }
    }
}

/// Retains one nonempty packed set, including its cursor header and all planes.
struct NonEmpty<'a, Tag, Raw, const N: usize, M> {
    state: &'a set::State<Tag, Raw, N, M>,
}

impl<'a, Tag, Raw, const N: usize, M> NonEmpty<'a, Tag, Raw, N, M> {
    fn new(state: &'a set::State<Tag, Raw, N, M>) -> Option<(Self, NonZero<usize>)> {
        let bits = NonZero::new(state.block.extent().shape().bits())?;
        Some((Self { state }, bits))
    }

    /// The retained nonempty allocation includes all N initialized cursors.
    fn cursor(&self, plane: set::Id<N>) -> &'a cell::Cell<usize> {
        // SAFETY: Planes::try_allocate initializes N cursor cells before the
        // planes whenever bits != 0. NonEmpty retains that exact allocation,
        // and Id can only be constructed for an offset strictly below N.
        unsafe { &self.state.block.get_unchecked(plane.offset()).value }
    }

    fn words(&self, plane: set::Id<N>) -> &'a [bitmap::Word] {
        let shape = self.state.block.extent().shape();
        // SAFETY: this exact nonempty packed allocation contains every bounded plane.
        unsafe {
            slice::from_raw_parts(
                self.state
                    .block
                    .as_ptr()
                    .add(N + plane.offset() * shape.words()),
                shape.words(),
            )
        }
    }
}

impl<S, Tag, Raw, const N: usize> Planes<S, index::Domain<Tag, Raw>, N>
where
    S: crate::depot::raw::SetSource<Tag, Raw, N>,
{
    pub(in crate::depot::index) const fn new(source: S) -> Self {
        Self {
            source,
            domain: marker::PhantomData,
        }
    }

    pub(in crate::depot::index) fn front(
        &self,
        plane: set::Id<N>,
    ) -> Option<(&[bitmap::Word], NonZero<usize>, &cell::Cell<usize>)> {
        let (view, bits) = NonEmpty::new(self.source.planes())?;
        Some((view.words(plane), bits, view.cursor(plane)))
    }
}

// SAFETY: the retained source owns every initialized plane in one immutable domain.
unsafe impl<S, Tag, Raw, const N: usize> bitmap::raw::Words
    for Planes<S, index::Domain<Tag, Raw>, N>
where
    S: crate::depot::raw::SetSource<Tag, Raw, N>,
{
    type Plane = set::Id<N>;
    type Size = u32;

    fn shape(&self) -> bitmap::Shape {
        self.source.planes().block.extent().shape()
    }

    fn words(&self, plane: Self::Plane) -> &[bitmap::Word] {
        let Some((view, _)) = NonEmpty::new(self.source.planes()) else {
            return &[];
        };
        view.words(plane)
    }
    fn row(entry: bitmap::raw::Row<&Self>, plane: Self::Plane) -> &[bitmap::Word] {
        NonEmpty {
            state: entry.source().source.planes(),
        }
        .words(plane)
    }
}
