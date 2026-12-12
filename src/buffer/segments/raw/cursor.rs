use crate::{
    buffer::{
        self,
        segments::{ranges, scatter},
    },
    depot::arena::linked,
};
use std::{iter, num::NonZero};

enum Current<'a, 'd, R: Copy> {
    Contiguous(Option<&'a [u8]>),
    Ranges(ranges::raw::Iter<'a, 'd, true>, R),
}

impl<'a, 'd, R: Copy> Current<'a, 'd, R> {
    unsafe fn part(part: &'a super::Part<'d>, ranges: R, saved: u32) -> (Self, usize) {
        match part {
            super::Part::Contiguous(owner) => {
                let bytes = owner.as_ref();
                (Self::Contiguous(Some(bytes)), bytes.len())
            }
            super::Part::Ranges(owner, _) => {
                let next = if saved == u32::MAX {
                    owner.first
                } else {
                    saved
                };
                // SAFETY: the caller supplies a fresh or retained index in this part.
                let cursor = unsafe { owner.iter_from::<true>(next) };
                (Self::Ranges(cursor, ranges), owner.len.get())
            }
        }
    }

    fn next(&mut self) -> Option<(u32, &'a [u8])> {
        match self {
            Self::Contiguous(bytes) => Some((u32::MAX, bytes.take()?)),
            Self::Ranges(ranges, _) => Some((ranges::raw::Iter::position(ranges), ranges.next()?)),
        }
    }
}

#[derive(Clone)]
enum Parts<'a, 'd, R: Copy> {
    Ranged(linked::Iter<'a, super::Part<'d>>, R),
    Plain(linked::Iter<'a, super::Run<'d>>),
}

#[derive(Clone)]
pub struct Cursor<'a, 'd, R: Copy = ()> {
    ranges: Option<(ranges::raw::Iter<'a, 'd, true>, R)>,
    parts: Option<Parts<'a, 'd, R>>,
    current: &'a [u8],
    rest: usize,
}

impl<'a, 'd, R: Copy> Cursor<'a, 'd, R> {
    pub(super) fn new<I: Copy>(source: &'a super::Data<'d, I, R>) -> Self {
        let (current, ranges, parts, rest) = match &source.state {
            super::State::Contiguous { owner, .. } => {
                (owner.as_ref(), None, None, owner.len().get())
            }
            super::State::Ranges { owner, ranges } => (
                &[][..],
                Some((owner.iter::<true>(), *ranges)),
                None,
                owner.len.get(),
            ),
            super::State::Plain(held) => {
                return Self::plain(super::Bound::from(held));
            }
            super::State::Ranged(super::Held { root, key }, ranges) => match key.decode() {
                super::Occupied::Single(index) => match unsafe { root.nodes.value(index) } {
                    super::Part::Contiguous(owner) => {
                        (owner.as_ref(), None, None, owner.len().get())
                    }
                    super::Part::Ranges(owner, _) => (
                        &[][..],
                        Some((owner.iter::<true>(), *ranges)),
                        None,
                        owner.len.get(),
                    ),
                },
                super::Occupied::Multi(index) => {
                    let row = unsafe { root.rows.value(index) };
                    (
                        &[][..],
                        None,
                        Some(Parts::Ranged(
                            unsafe { linked::Iter::new(&root.nodes, row.links.head_raw()) },
                            *ranges,
                        )),
                        row.totals.len.get(),
                    )
                }
            },
        };
        Self::start(current, ranges, parts, rest)
    }

    pub(super) fn plain(bound: super::Bound<'a, super::Run<'d>>) -> Self {
        let root = bound.root;
        let (current, parts, rest) = match bound.state {
            super::Occupied::Single(index) => {
                let owner = unsafe { root.nodes.value(index) };
                (owner.as_ref(), None, owner.len().get())
            }
            super::Occupied::Multi(index) => {
                let row = unsafe { root.rows.value(index) };
                (
                    &[][..],
                    Some(Parts::Plain(unsafe {
                        linked::Iter::new(&root.nodes, row.links.head_raw())
                    })),
                    row.totals.len.get(),
                )
            }
        };
        Self::start(current, None, parts, rest)
    }

    fn start(
        current: &'a [u8],
        ranges: Option<(ranges::raw::Iter<'a, 'd, true>, R)>,
        parts: Option<Parts<'a, 'd, R>>,
        rest: usize,
    ) -> Self {
        let mut cursor = Self {
            ranges,
            parts,
            current,
            rest,
        };
        if cursor.current.is_empty() {
            cursor.current = cursor.next_run();
        }
        cursor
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

    fn next_run(&mut self) -> &'a [u8] {
        loop {
            if let Some((ranges, _)) = self.ranges.as_mut() {
                if let Some(bytes) = ranges.next() {
                    return bytes;
                }
                self.ranges = None;
            }
            let Some(parts) = self.parts.as_mut() else {
                return &[];
            };
            match parts {
                Parts::Plain(parts) => {
                    return match parts.next() {
                        Some(owner) => owner.as_ref(),
                        None => &[],
                    };
                }
                Parts::Ranged(parts, ranges) => match parts.next() {
                    Some(super::Part::Contiguous(owner)) => return owner.as_ref(),
                    Some(super::Part::Ranges(owner, _)) => {
                        self.ranges = Some((owner.iter::<true>(), *ranges))
                    }
                    None => return &[],
                },
            }
        }
    }

    fn advance_run(&mut self, cap: usize) -> &'a [u8] {
        let len = cap.min(self.current.len());
        let (bytes, suffix) = self.current.split_at(len);
        self.rest -= len;
        self.current = if suffix.is_empty() {
            self.next_run()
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

unsafe impl<'a, R: Copy> buffer::raw::Scatter<'a> for Cursor<'a, '_, R> {
    fn remaining(&self) -> usize {
        self.rest
    }

    unsafe fn advance<const MAX: usize>(
        &mut self,
        cap: NonZero<usize>,
    ) -> buffer::raw::Chunk<'a, MAX> {
        let bytes = self.advance_run(cap.get());
        unsafe { buffer::raw::Chunk::new(bytes) }
    }
}

impl<'a, 'd, R: Copy> Cursor<'a, 'd, R> {
    pub(super) unsafe fn resume<I: Copy>(
        source: &'a super::Data<'d, I, R>,
        position: &mut scatter::raw::Position,
        offset: usize,
    ) -> Self {
        let mut parts = None;
        let (mut current, len) = match &source.state {
            super::State::Contiguous { owner, .. } => {
                *position = scatter::raw::Position::new();
                let bytes = owner.as_ref();
                let rest = bytes.len() - offset;
                // SAFETY: the caller admits offset inside this unchanged owner.
                let current = unsafe { buffer::raw::range(bytes.as_ptr(), offset, rest) };
                return Self {
                    current,
                    rest,
                    ..Self::empty()
                };
            }
            super::State::Ranges { owner, ranges } => {
                position.index = linked::raw::Index::NONE;
                if position.range == u32::MAX {
                    position.range = owner.first;
                    position.start = 0;
                }
                (
                    Current::Ranges(unsafe { owner.iter_from::<true>(position.range) }, *ranges),
                    owner.len.get(),
                )
            }
            super::State::Plain(super::Held { root, key }) => match key.decode() {
                super::Occupied::Single(index) => {
                    position.index = index;
                    let owner = unsafe { root.nodes.value(index) };
                    (Current::Contiguous(Some(owner.as_ref())), owner.len().get())
                }
                super::Occupied::Multi(index) => {
                    let (mut rest, len) = unsafe { chain(root, index, position) };
                    let Some(owner) = rest.next() else {
                        return Cursor::empty();
                    };
                    parts = Some(Parts::Plain(rest));
                    (Current::Contiguous(Some(owner.as_ref())), len)
                }
            },
            super::State::Ranged(super::Held { root, key }, ranges) => match key.decode() {
                super::Occupied::Single(index) => {
                    position.index = index;
                    let part = unsafe { root.nodes.value(index) };
                    unsafe { Current::part(part, *ranges, position.range) }
                }
                super::Occupied::Multi(index) => {
                    let (mut rest, len) = unsafe { chain(root, index, position) };
                    let Some(part) = rest.next() else {
                        return Cursor::empty();
                    };
                    parts = Some(Parts::Ranged(rest, *ranges));
                    (
                        unsafe { Current::part(part, *ranges, position.range) }.0,
                        len,
                    )
                }
            },
        };
        loop {
            if let Some((range, bytes)) = current.next() {
                let skip = offset - position.start;
                if skip < bytes.len() {
                    position.range = range;
                    return Cursor {
                        ranges: match current {
                            Current::Contiguous(_) => None,
                            Current::Ranges(ranges, proof) => Some((ranges, proof)),
                        },
                        parts,
                        current: unsafe {
                            buffer::raw::range(bytes.as_ptr(), skip, bytes.len() - skip)
                        },
                        rest: len - offset,
                    };
                }
                position.start += bytes.len();
            } else {
                let Some(rest) = parts.as_mut() else {
                    return Cursor::empty();
                };
                let (index, next) = match rest {
                    Parts::Ranged(rest, ranges) => {
                        let Some((index, part)) = rest.next_entry() else {
                            return Cursor::empty();
                        };
                        (index, unsafe { Current::part(part, *ranges, u32::MAX) }.0)
                    }
                    Parts::Plain(rest) => {
                        let Some((index, owner)) = rest.next_entry() else {
                            return Cursor::empty();
                        };
                        (index, Current::Contiguous(Some(owner.as_ref())))
                    }
                };
                position.index = index;
                current = next;
            }
        }
    }
}

unsafe fn chain<'a, T, L>(
    root: &'a super::Header<T, L>,
    index: linked::raw::Index,
    position: &mut scatter::raw::Position,
) -> (linked::Iter<'a, T>, usize) {
    // SAFETY: index names the live chain and the checkpoint belongs to it.
    let row = unsafe { root.rows.value(index) };
    if position.index == linked::raw::Index::NONE {
        position.index = row.links.head_raw();
    }
    let rest = unsafe { linked::Iter::new(&root.nodes, position.index) };
    (rest, row.totals.len.get())
}
