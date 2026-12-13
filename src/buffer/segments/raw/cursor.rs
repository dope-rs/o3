use crate::{
    buffer::{
        segments::{ranges, scatter},
        storage::{self, sealed},
    },
    depot::arena::linked,
};
use std::{convert::Infallible, iter, num::NonZero};

pub(in crate::buffer::segments) struct Saved<'a, 'd>(&'a ranges::Owned<'d>, u32);

impl<'a, 'd> Saved<'a, 'd> {
    pub(in crate::buffer::segments) fn into_parts(self) -> (&'a ranges::Owned<'d>, u32) {
        (self.0, self.1)
    }
}

#[derive(Clone)]
enum Parts<'a, 'd, R: Copy> {
    Ranged(linked::Iter<'a, super::Part<'d>>, R),
    Plain(linked::Iter<'a, super::Run<'d>>),
}

#[derive(Clone)]
pub struct Cursor<'a, 'd, R: Copy = ()> {
    ranges: Option<(ranges::Iter<'a, 'd, true>, R)>,
    parts: Option<Parts<'a, 'd, R>>,
    current: &'a [u8],
    rest: usize,
}

impl<'a, 'd, R: Copy> Cursor<'a, 'd, R> {
    pub(super) fn first<I: Copy>(source: &'a super::Data<'d, I, R>) -> Self {
        // SAFETY: a fresh checkpoint starts at the first byte of a nonempty owner.
        let Ok(cursor) = unsafe {
            Self::open::<Infallible, false, I>(source, &mut scatter::raw::Position::new(), 0)
        };
        cursor
    }

    pub(in crate::buffer::segments::raw) fn plain(bound: super::Bound<'a, super::Run<'d>>) -> Self {
        match bound.entry() {
            super::Occupied::Single(member) => {
                let current = member.get().as_ref();
                Self {
                    current,
                    rest: current.len(),
                    ..Self::empty()
                }
            }
            super::Occupied::Multi(member) => {
                let row = member.get();
                let mut iter = super::Walk(&bound.root.nodes, row.links.head_raw()).iter();
                let Some(first) = iter.next() else {
                    return Self::empty();
                };
                Self {
                    current: first.as_ref(),
                    parts: Some(Parts::Plain(iter)),
                    rest: row.totals.len.get(),
                    ..Self::empty()
                }
            }
        }
    }

    pub fn empty() -> Self {
        Self {
            ranges: None,
            parts: None,
            current: &[],
            rest: 0,
        }
    }

    pub fn chunk(&self) -> &[u8] {
        self.current
    }

    pub const fn remaining(&self) -> usize {
        self.rest
    }

    pub fn advance(&mut self, amount: usize) {
        let mut left = amount.min(self.rest);
        while left != 0 {
            left -= self.advance_run(left).len();
        }
    }

    unsafe fn next_run<const SAVE: bool>(
        ranges: &mut Option<(ranges::Iter<'a, 'd, true>, R)>,
        parts: &mut Option<Parts<'a, 'd, R>>,
        position: &mut scatter::raw::Position,
        offset: usize,
    ) -> Option<&'a [u8]> {
        'seek: loop {
            let bytes = 'run: {
                if let Some((runs, _)) = ranges.as_mut() {
                    let range = ranges::Iter::position(runs);
                    if let Some(bytes) = runs.next() {
                        if SAVE {
                            position.range = range;
                        }
                        break 'run bytes;
                    }
                    *ranges = None;
                    if SAVE {
                        position.range = u32::MAX;
                    }
                }
                match parts.as_mut()? {
                    Parts::Plain(parts) => {
                        let (index, owner) = parts.next_entry()?;
                        if SAVE {
                            position.index = index;
                        }
                        owner.as_ref()
                    }
                    Parts::Ranged(parts, proof) => {
                        let (index, part) = parts.next_entry()?;
                        if SAVE {
                            position.index = index;
                        }
                        match part {
                            super::Part::Contiguous(owner) => owner.as_ref(),
                            super::Part::Ranges(owner, _) => {
                                *ranges =
                                    Some((unsafe { resume::<SAVE>(owner, position) }, *proof));
                                continue 'seek;
                            }
                        }
                    }
                }
            };
            if !SAVE {
                return Some(bytes);
            }
            if let Some(suffix @ [_, ..]) = bytes.get(offset - position.start..) {
                return Some(suffix);
            }
            position.start += bytes.len();
        }
    }

    pub(in crate::buffer) fn advance_run(&mut self, cap: usize) -> &'a [u8] {
        let len = cap.min(self.current.len());
        let (bytes, suffix) = self.current.split_at(len);
        self.rest -= len;
        self.current = if suffix.is_empty() {
            unsafe {
                Self::next_run::<false>(
                    &mut self.ranges,
                    &mut self.parts,
                    &mut scatter::raw::Position::new(),
                    0,
                )
            }
            .unwrap_or_default()
        } else {
            suffix
        };
        bytes
    }
}

impl<'a, R: Copy> Iterator for Cursor<'a, '_, R> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest == 0 {
            return None;
        }
        Some(self.advance_run(usize::MAX))
    }
}

impl<R: Copy> iter::FusedIterator for Cursor<'_, '_, R> {}

impl<'a, 'd, R: Copy> Cursor<'a, 'd, R> {
    /// # Safety
    /// The checkpoint is fresh or rebased on this same live owner.
    pub(in crate::buffer::segments) unsafe fn select<I: Copy>(
        source: &'a super::Data<'d, I, R>,
        position: &mut scatter::raw::Position,
        offset: usize,
    ) -> Result<Self, NonZero<usize>> {
        unsafe { Self::open::<NonZero<usize>, true, I>(source, position, offset) }
    }

    unsafe fn open<E: Admission, const SAVE: bool, I: Copy>(
        source: &'a super::Data<'d, I, R>,
        position: &mut scatter::raw::Position,
        offset: usize,
    ) -> Result<Self, E> {
        let mut parts = None;
        let mut ranges = None;
        let mut saved = *position;
        let rest = match &source.state {
            super::State::Contiguous { owner, .. } => {
                return unsafe {
                    Self::span::<E, SAVE>(owner, linked::raw::Index::NONE, position, offset)
                };
            }
            super::State::Ranges {
                owner,
                ranges: proof,
            } => {
                let rest = admit::<E, SAVE>(owner.len, &mut saved, offset)?;
                ranges = Some((unsafe { resume::<SAVE>(owner, &saved) }, *proof));
                rest
            }
            super::State::Plain(held) => {
                let bound = super::Bound::from(held);
                match bound.entry() {
                    super::Occupied::Single(member) => {
                        let index = member.index();
                        return unsafe {
                            Self::span::<E, SAVE>(member.get(), index, position, offset)
                        };
                    }
                    super::Occupied::Multi(member) => {
                        let (iter, rest) = unsafe {
                            chain::<E, SAVE, _, _>(
                                &bound.root.nodes,
                                member.get(),
                                &mut saved,
                                offset,
                            )?
                        };
                        parts = Some(Parts::Plain(iter));
                        rest
                    }
                }
            }
            super::State::Ranged(held, proof) => {
                let bound = super::Bound::from(held);
                match bound.entry() {
                    super::Occupied::Single(member) => {
                        let index = member.index();
                        match member.get() {
                            super::Part::Contiguous(owner) => {
                                return unsafe {
                                    Self::span::<E, SAVE>(owner, index, position, offset)
                                };
                            }
                            super::Part::Ranges(owner, _) => {
                                let rest = admit::<E, SAVE>(owner.len, &mut saved, offset)?;
                                saved.index = index;
                                ranges = Some((unsafe { resume::<SAVE>(owner, &saved) }, *proof));
                                rest
                            }
                        }
                    }
                    super::Occupied::Multi(member) => {
                        let (iter, rest) = unsafe {
                            chain::<E, SAVE, _, _>(
                                &bound.root.nodes,
                                member.get(),
                                &mut saved,
                                offset,
                            )?
                        };
                        parts = Some(Parts::Ranged(iter, *proof));
                        rest
                    }
                }
            }
        };
        let Some(current) =
            (unsafe { Self::next_run::<SAVE>(&mut ranges, &mut parts, &mut saved, offset) })
        else {
            return Ok(Self::empty());
        };
        if SAVE {
            *position = saved;
        }
        Ok(Self {
            ranges,
            parts,
            current,
            rest,
        })
    }

    unsafe fn span<E: Admission, const SAVE: bool>(
        owner: &'a super::Run<'d>,
        index: linked::raw::Index,
        position: &mut scatter::raw::Position,
        offset: usize,
    ) -> Result<Self, E> {
        let bytes = storage::NonEmpty::from_run(owner);
        let rest = E::rest(bytes.len(), offset)?;
        if SAVE {
            *position = scatter::raw::Position {
                index,
                ..scatter::raw::Position::new()
            };
        }
        // SAFETY: the checked offset or caller proof selects this live suffix.
        let current = unsafe { sealed::range(bytes.into_storage().as_ptr(), offset, rest) };
        Ok(Self {
            current,
            rest,
            ..Self::empty()
        })
    }
}

unsafe fn resume<'a, 'd, const SAVE: bool>(
    owner: &'a ranges::Owned<'d>,
    position: &scatter::raw::Position,
) -> ranges::Iter<'a, 'd, true> {
    if SAVE && position.range != u32::MAX {
        Saved(owner, position.range).into()
    } else {
        owner.iter()
    }
}

trait Admission: Sized {
    fn rest(len: NonZero<usize>, offset: usize) -> Result<usize, Self>;
}

impl Admission for NonZero<usize> {
    fn rest(len: Self, offset: usize) -> Result<usize, Self> {
        if offset >= len.get() {
            return Err(len);
        }
        Ok(len.get() - offset)
    }
}

impl Admission for Infallible {
    fn rest(len: NonZero<usize>, offset: usize) -> Result<usize, Self> {
        Ok(len.get() - offset)
    }
}

fn admit<E: Admission, const REWIND: bool>(
    len: NonZero<usize>,
    position: &mut scatter::raw::Position,
    offset: usize,
) -> Result<usize, E> {
    let rest = E::rest(len, offset)?;
    if REWIND && offset < position.start {
        *position = scatter::raw::Position::new();
    }
    Ok(rest)
}

unsafe fn chain<'a, E: Admission, const SAVE: bool, T, L>(
    nodes: &'a linked::raw::Store<T>,
    row: &'a super::Descriptor<L>,
    position: &mut scatter::raw::Position,
    offset: usize,
) -> Result<(linked::Iter<'a, T>, usize), E> {
    let rest = admit::<E, SAVE>(row.totals.len, position, offset)?;
    let index = if SAVE && position.index != linked::raw::Index::NONE {
        position.index
    } else {
        row.links.head_raw()
    };
    Ok((super::Walk(nodes, index).iter(), rest))
}
