use crate::{
    buffer::{
        self,
        segments::{ranges, scatter},
    },
    depot::arena::linked,
};
use std::{convert::Infallible, iter, num::NonZero};

enum Current<'a, 'd, R: Copy> {
    Contiguous(Option<&'a [u8]>),
    Ranges(ranges::raw::Iter<'a, 'd, true>, R),
}

impl<'a, 'd, R: Copy> Current<'a, 'd, R> {
    fn part(part: &'a super::Part<'d>, ranges: R) -> Self {
        match part {
            super::Part::Contiguous(owner) => Self::Contiguous(Some(owner.as_ref())),
            super::Part::Ranges(owner, _) => Self::Ranges(owner.iter::<true>(), ranges),
        }
    }

    fn next(&mut self) -> Option<&'a [u8]> {
        match self {
            Self::Contiguous(bytes) => bytes.take(),
            Self::Ranges(ranges, _) => ranges.next(),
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
            super::State::Plain { root, key } => {
                return unsafe { Self::plain(root.get(), key.occupied()) };
            }
            super::State::Ranged { root, key, ranges } => match unsafe { key.occupied() } {
                super::Occupied::Single(index) => match unsafe { root.get().nodes.value(index) } {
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
                    let row = unsafe { root.get().rows.value(index) };
                    (
                        &[][..],
                        None,
                        Some(Parts::Ranged(
                            unsafe { linked::Iter::new(&root.get().nodes, row.links.head_raw()) },
                            *ranges,
                        )),
                        row.totals.len.get(),
                    )
                }
            },
        };
        Self::start(current, ranges, parts, rest)
    }

    unsafe fn plain(root: &'a super::Plain<'d>, key: super::Occupied) -> Self {
        let (current, parts, rest) = match key {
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

impl<'a, 'd> Cursor<'a, 'd, Infallible> {
    /// # Safety
    /// key belongs to this live root; its nodes and bytes remain borrowed.
    pub unsafe fn from_key(root: &'a super::Plain<'d>, key: &'a super::Key) -> Self {
        match key.state() {
            None => Self::empty(),
            Some(key) => unsafe { Self::plain(root, key) },
        }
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
                (Current::Contiguous(Some(owner.as_ref())), owner.len().get())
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
            super::State::Plain { root, key } => match unsafe { key.occupied() } {
                super::Occupied::Single(index) => {
                    position.index = index;
                    let owner = unsafe { root.get().nodes.value(index) };
                    (Current::Contiguous(Some(owner.as_ref())), owner.len().get())
                }
                super::Occupied::Multi(index) => {
                    let row = unsafe { root.get().rows.value(index) };
                    if position.index == linked::raw::Index::NONE {
                        position.index = row.links.head_raw();
                    }
                    let mut rest = unsafe { linked::Iter::new(&root.get().nodes, position.index) };
                    let Some(owner) = rest.next() else {
                        return Cursor::empty();
                    };
                    parts = Some(Parts::Plain(rest));
                    (
                        Current::Contiguous(Some(owner.as_ref())),
                        row.totals.len.get(),
                    )
                }
            },
            super::State::Ranged { root, key, ranges } => match unsafe { key.occupied() } {
                super::Occupied::Single(index) => {
                    position.index = index;
                    match unsafe { root.get().nodes.value(index) } {
                        super::Part::Contiguous(owner) => {
                            (Current::Contiguous(Some(owner.as_ref())), owner.len().get())
                        }
                        super::Part::Ranges(owner, _) => {
                            let index = if position.range == u32::MAX {
                                owner.first
                            } else {
                                position.range
                            };
                            (
                                Current::Ranges(unsafe { owner.iter_from::<true>(index) }, *ranges),
                                owner.len.get(),
                            )
                        }
                    }
                }
                super::Occupied::Multi(index) => {
                    let row = unsafe { root.get().rows.value(index) };
                    if position.index == linked::raw::Index::NONE {
                        position.index = row.links.head_raw();
                    }
                    let mut rest = unsafe { linked::Iter::new(&root.get().nodes, position.index) };
                    let Some(part) = rest.next() else {
                        return Cursor::empty();
                    };
                    let current = match part {
                        super::Part::Contiguous(owner) => Current::Contiguous(Some(owner.as_ref())),
                        super::Part::Ranges(owner, _) => {
                            let index = if position.range == u32::MAX {
                                owner.first
                            } else {
                                position.range
                            };
                            Current::Ranges(unsafe { owner.iter_from::<true>(index) }, *ranges)
                        }
                    };
                    parts = Some(Parts::Ranged(rest, *ranges));
                    (current, row.totals.len.get())
                }
            },
        };
        loop {
            let range = match &current {
                Current::Contiguous(_) => u32::MAX,
                Current::Ranges(ranges, _) => ranges.position(),
            };
            if let Some(bytes) = current.next() {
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
                        (index, Current::part(part, *ranges))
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
