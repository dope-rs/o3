use std::{iter, num::NonZero, ops, ptr};

use crate::{
    buffer::{
        raw, resident,
        segments::{key::Occupied, scatter::raw::Position},
        storage::NonEmpty,
    },
    depot::arena::{linked, linked::slots},
    mem::rc,
};

use super::{Data, Part, State, head, ranges};

pub struct Segments<'a, 'd, I: Copy = (), R: Copy = ()> {
    source: &'a Data<'d, I, R>,
    node: *const (),
    range: u32,
}

impl<'a, 'd, I: Copy, R: Copy> Segments<'a, 'd, I, R> {
    fn new(source: &'a Data<'d, I, R>) -> Self {
        let (node, range) = match &source.state {
            State::Contiguous { .. } => (ptr::null(), 0),
            State::Ranges { owner, .. } => (ptr::null(), owner.first_index()),
            State::Plain { root, key } => {
                let index = match unsafe { key.occupied() } {
                    Occupied::Single(index) => index,
                    Occupied::Multi(index) => unsafe { root.get().descriptors.value(index) }
                        .links
                        .head_raw(),
                };
                (
                    ptr::from_ref(unsafe { root.get().nodes.slot(index.raw()) }).cast(),
                    0,
                )
            }
            State::Ranged { root, key, .. } => {
                let index = match unsafe { key.occupied() } {
                    Occupied::Single(index) => index,
                    Occupied::Multi(index) => unsafe { root.get().descriptors.value(index) }
                        .links
                        .head_raw(),
                };
                let node = unsafe { root.get().nodes.slot(index.raw()) };
                let range = Self::first_range(unsafe { &*node.value_ptr() });
                (ptr::from_ref(node).cast(), range)
            }
        };
        Self {
            source,
            node,
            range,
        }
    }

    fn first_range(part: &Part<'_>) -> u32 {
        match part {
            Part::Contiguous(_) => 0,
            Part::Ranges(owner, _) => owner.first_index(),
        }
    }

    fn next_node(&mut self, node: &'a slots::Node<Part<'d>>) {
        self.node = match &self.source.state {
            State::Ranged { root, .. } => match node.next::<()>().get() {
                Some(index) => ptr::from_ref(unsafe { root.get().nodes.slot(index) }).cast(),
                None => ptr::null(),
            },
            _ => ptr::null(),
        };
        if let Some(node) = unsafe { self.node.cast::<slots::Node<Part<'d>>>().as_ref() } {
            self.range = Self::first_range(unsafe { &*node.value_ptr() });
        }
    }
}

impl<'a, 'd, I: Copy, R: Copy> Iterator for Segments<'a, 'd, I, R> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        if let State::Plain { root, .. } = &self.source.state {
            let node = unsafe {
                self.node
                    .cast::<slots::Node<NonEmpty<resident::Shared<'d>>>>()
                    .as_ref()
            }?;
            let owner: &'a NonEmpty<resident::Shared<'d>> = unsafe { &*node.value_ptr() };
            self.node = match node.next::<()>().get() {
                Some(index) => ptr::from_ref(unsafe { root.get().nodes.slot(index) }).cast(),
                None => ptr::null(),
            };
            return Some(owner.as_ref());
        }
        loop {
            if let Some(node) = unsafe { self.node.cast::<slots::Node<Part<'d>>>().as_ref() } {
                let part: &'a Part<'d> = unsafe { &*node.value_ptr() };
                match part {
                    Part::Contiguous(owner) => {
                        self.next_node(node);
                        return Some(owner.as_ref());
                    }
                    Part::Ranges(owner, _) => {
                        if let Some(bytes) = unsafe { owner.next::<false>(&mut self.range) } {
                            return Some(bytes);
                        }
                        self.next_node(node);
                    }
                }
            } else {
                return match &self.source.state {
                    State::Plain { .. } | State::Ranged { .. } => None,
                    State::Contiguous { owner, .. } if self.range == 0 => {
                        self.range = 1;
                        Some(owner.as_ref())
                    }
                    State::Contiguous { .. } => None,
                    State::Ranges { owner, .. } => unsafe { owner.next::<false>(&mut self.range) },
                };
            }
        }
    }
}

impl<I: Copy, R: Copy> iter::FusedIterator for Segments<'_, '_, I, R> {}

enum Current<'a, 'd, R: Copy> {
    Contiguous(Option<&'a [u8]>),
    Ranges(ranges::Iter<'a, 'd, true>, R),
}

impl<'a, 'd, R: Copy> Current<'a, 'd, R> {
    fn part(part: &'a Part<'d>, ranges: R) -> Self {
        match part {
            Part::Contiguous(owner) => Self::Contiguous(Some(owner.as_ref())),
            Part::Ranges(owner, _) => Self::Ranges(owner.iter::<true>(), ranges),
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
    Ranged(linked::Iter<'a, Part<'d>>, R),
    Plain(linked::Iter<'a, NonEmpty<resident::Shared<'d>>>),
}

#[derive(Clone)]
pub struct Cursor<'a, 'd, R: Copy = ()> {
    ranges: Option<(ranges::Iter<'a, 'd, true>, R)>,
    parts: Option<Parts<'a, 'd, R>>,
    current: &'a [u8],
    remaining: usize,
}

impl<'a, 'd, R: Copy> Cursor<'a, 'd, R> {
    fn new<I: Copy>(source: &'a Data<'d, I, R>) -> Self {
        let (current, ranges, parts, remaining) = match &source.state {
            State::Contiguous { owner, .. } => (owner.as_ref(), None, None, owner.len().get()),
            State::Ranges { owner, ranges } => (
                &[][..],
                Some((owner.iter::<true>(), *ranges)),
                None,
                owner.len(),
            ),
            State::Plain { root, key } => {
                return unsafe { Self::plain(root.get(), key.occupied()) };
            }
            State::Ranged { root, key, ranges } => match unsafe { key.occupied() } {
                Occupied::Single(index) => match unsafe { root.get().nodes.value(index) } {
                    Part::Contiguous(owner) => (owner.as_ref(), None, None, owner.len().get()),
                    Part::Ranges(owner, _) => (
                        &[][..],
                        Some((owner.iter::<true>(), *ranges)),
                        None,
                        owner.len(),
                    ),
                },
                Occupied::Multi(index) => {
                    let descriptor = unsafe { root.get().descriptors.value(index) };
                    (
                        &[][..],
                        None,
                        Some(Parts::Ranged(
                            unsafe {
                                linked::Iter::new(&root.get().nodes, descriptor.links.head_raw())
                            },
                            *ranges,
                        )),
                        descriptor.totals.len.get(),
                    )
                }
            },
        };
        let mut cursor = Self {
            ranges,
            parts,
            current,
            remaining,
        };
        if cursor.current.is_empty() {
            cursor.current = cursor.next_run();
        }
        cursor
    }

    unsafe fn plain(
        root: &'a super::pool::Header<NonEmpty<resident::Shared<'d>>>,
        key: Occupied,
    ) -> Self {
        let (current, parts, remaining) = match key {
            Occupied::Single(index) => {
                let owner = unsafe { root.nodes.value(index) };
                (owner.as_ref(), None, owner.len().get())
            }
            Occupied::Multi(index) => {
                let descriptor = unsafe { root.descriptors.value(index) };
                (
                    &[][..],
                    Some(Parts::Plain(unsafe {
                        linked::Iter::new(&root.nodes, descriptor.links.head_raw())
                    })),
                    descriptor.totals.len.get(),
                )
            }
        };
        let mut cursor = Self {
            ranges: None,
            parts,
            current,
            remaining,
        };
        if cursor.current.is_empty() {
            cursor.current = cursor.next_run();
        }
        cursor
    }

    fn empty() -> Self {
        Self {
            ranges: None,
            parts: None,
            current: &[],
            remaining: 0,
        }
    }

    pub fn chunk(&self) -> &[u8] {
        self.current
    }

    pub const fn remaining(&self) -> usize {
        self.remaining
    }

    pub fn advance(&mut self, amount: usize) {
        let mut left = amount.min(self.remaining);
        while left != 0 {
            left -= self.advance_bytes(left).len();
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
                    Some(Part::Contiguous(owner)) => return owner.as_ref(),
                    Some(Part::Ranges(owner, _)) => {
                        self.ranges = Some((owner.iter::<true>(), *ranges))
                    }
                    None => return &[],
                },
            }
        }
    }

    fn advance_bytes(&mut self, cap: usize) -> &'a [u8] {
        let len = cap.min(self.current.len());
        let (bytes, suffix) = self.current.split_at(len);
        self.remaining -= len;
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
        if self.remaining == 0 {
            return None;
        }
        Some(self.advance_bytes(usize::MAX))
    }
}

impl<R: Copy> iter::FusedIterator for Cursor<'_, '_, R> {}

impl<'d, I: Copy, R: Copy> Data<'d, I, R> {
    pub fn segments(&self) -> Segments<'_, 'd, I, R> {
        Segments::new(self)
    }
    pub fn runs(&self) -> Cursor<'_, 'd, R> {
        Cursor::new(self)
    }
}

unsafe impl<'d, I: Copy, R: Copy> raw::Chunks for Data<'d, I, R> {
    type Cursor<'a>
        = Cursor<'a, 'd, R>
    where
        Self: 'a;

    fn len(&self) -> usize {
        Data::len(self).get()
    }

    fn chunks(&self) -> Self::Cursor<'_> {
        Cursor::new(self)
    }
}

unsafe impl<'a, R: Copy> raw::Scatter<'a> for Cursor<'a, '_, R> {
    fn remaining(&self) -> usize {
        self.remaining
    }

    unsafe fn advance<const MAX: usize>(&mut self, cap: NonZero<usize>) -> raw::Chunk<'a, MAX> {
        let bytes = self.advance_bytes(cap.get());
        unsafe { raw::Chunk::new(bytes) }
    }
}

impl<'d, I: Copy, R: Copy> Data<'d, I, R> {
    /// # Safety
    /// Position is fresh or belongs to this same owner after completed prefix
    /// rebases. Surviving nodes, ranges and bytes are unchanged. Offset is below
    /// len for a nonempty owner; an empty owner admits only zero.
    pub unsafe fn resume<'a>(
        &'a self,
        position: &mut Position,
        offset: usize,
    ) -> Cursor<'a, 'd, R> {
        if offset < position.start {
            *position = Position::new();
        }
        let mut parts = None;
        let (mut current, len) = match &self.state {
            State::Contiguous { owner, .. } => {
                *position = Position::new();
                (Current::Contiguous(Some(owner.as_ref())), owner.len().get())
            }
            State::Ranges { owner, ranges } => {
                position.index = slots::Index::NONE;
                if position.range == u32::MAX {
                    position.range = owner.first_index();
                    position.start = 0;
                }
                (
                    Current::Ranges(unsafe { owner.iter_from::<true>(position.range) }, *ranges),
                    owner.len(),
                )
            }
            State::Plain { root, key } => match unsafe { key.occupied() } {
                Occupied::Single(index) => {
                    position.index = index;
                    let owner = unsafe { root.get().nodes.value(index) };
                    (Current::Contiguous(Some(owner.as_ref())), owner.len().get())
                }
                Occupied::Multi(index) => {
                    let descriptor = unsafe { root.get().descriptors.value(index) };
                    if position.index == slots::Index::NONE {
                        position.index = descriptor.links.head_raw();
                    }
                    let mut rest = unsafe { linked::Iter::new(&root.get().nodes, position.index) };
                    let Some(owner) = rest.next() else {
                        return Cursor::empty();
                    };
                    parts = Some(Parts::Plain(rest));
                    (
                        Current::Contiguous(Some(owner.as_ref())),
                        descriptor.totals.len.get(),
                    )
                }
            },
            State::Ranged { root, key, ranges } => match unsafe { key.occupied() } {
                Occupied::Single(index) => {
                    position.index = index;
                    match unsafe { root.get().nodes.value(index) } {
                        Part::Contiguous(owner) => {
                            (Current::Contiguous(Some(owner.as_ref())), owner.len().get())
                        }
                        Part::Ranges(owner, _) => {
                            let index = if position.range == u32::MAX {
                                owner.first_index()
                            } else {
                                position.range
                            };
                            (
                                Current::Ranges(unsafe { owner.iter_from::<true>(index) }, *ranges),
                                owner.len(),
                            )
                        }
                    }
                }
                Occupied::Multi(index) => {
                    let descriptor = unsafe { root.get().descriptors.value(index) };
                    if position.index == slots::Index::NONE {
                        position.index = descriptor.links.head_raw();
                    }
                    let mut rest = unsafe { linked::Iter::new(&root.get().nodes, position.index) };
                    let Some(part) = rest.next() else {
                        return Cursor::empty();
                    };
                    let current = match part {
                        Part::Contiguous(owner) => Current::Contiguous(Some(owner.as_ref())),
                        Part::Ranges(owner, _) => {
                            let index = if position.range == u32::MAX {
                                owner.first_index()
                            } else {
                                position.range
                            };
                            Current::Ranges(unsafe { owner.iter_from::<true>(index) }, *ranges)
                        }
                    };
                    parts = Some(Parts::Ranged(rest, *ranges));
                    (current, descriptor.totals.len.get())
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
                        current: unsafe { raw::range(bytes.as_ptr(), skip, bytes.len() - skip) },
                        remaining: len - offset,
                    };
                }
                position.start += bytes.len();
            } else {
                let Some(rest) = parts.as_mut() else {
                    return Cursor::empty();
                };
                let (index, next) = match rest {
                    Parts::Ranged(rest, ranges) => {
                        let Some((index, part)) = rest.next_with_index() else {
                            return Cursor::empty();
                        };
                        (index, Current::part(part, *ranges))
                    }
                    Parts::Plain(rest) => {
                        let Some((index, owner)) = rest.next_with_index() else {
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

impl<'d> super::pool::Header<NonEmpty<resident::Shared<'d>>> {
    /// # Safety
    /// key belongs to this live root; its nodes and bytes remain borrowed.
    pub unsafe fn chunks<'a>(
        &'a self,
        key: &'a super::Key,
    ) -> Cursor<'a, 'd, std::convert::Infallible> {
        match key.state() {
            None => Cursor::empty(),
            Some(key) => unsafe { Cursor::plain(self, key) },
        }
    }
}

pub struct View<'a, 'd, R: Copy = ()> {
    span: Span<'a, 'd, R>,
}

enum Span<'a, 'd, R: Copy> {
    Contiguous {
        owner: &'a NonEmpty<resident::Shared<'d>>,
        bytes: ops::Range<usize>,
    },
    Ranges {
        owner: &'a ranges::Owned<'d>,
        index: u32,
        start: u32,
        end: u32,
        ranges: R,
    },
}

impl<'d, I: Copy, R: Copy> Data<'d, I, R> {
    pub fn segment(&mut self, mut index: usize) -> Option<View<'_, 'd, R>> {
        let span = match &self.state {
            State::Contiguous { owner, .. } => {
                if index != 0 {
                    return None;
                }
                Span::Contiguous {
                    owner,
                    bytes: 0..owner.len().get(),
                }
            }
            State::Ranges { owner, ranges } => {
                if index >= owner.count().get() as usize {
                    return None;
                }
                let index = owner.first + index as u32;
                let (start, end) = unsafe { owner.span(index) };
                Span::Ranges {
                    owner,
                    index,
                    start,
                    end,
                    ranges: *ranges,
                }
            }
            State::Plain { root, key } => {
                let mut nodes = unsafe {
                    linked::Iter::new(&root.get().nodes, head(root.get(), &key.occupied()))
                };
                loop {
                    let owner = nodes.next()?;
                    if index == 0 {
                        break Span::Contiguous {
                            owner,
                            bytes: 0..owner.len().get(),
                        };
                    }
                    index -= 1;
                }
            }
            State::Ranged { root, key, ranges } => {
                let mut nodes = unsafe {
                    linked::Iter::new(&root.get().nodes, head(root.get(), &key.occupied()))
                };
                loop {
                    let part = nodes.next()?;
                    let count = part.count().get() as usize;
                    if index < count {
                        break match part {
                            Part::Contiguous(owner) => Span::Contiguous {
                                owner,
                                bytes: 0..owner.len().get(),
                            },
                            Part::Ranges(owner, _) => {
                                let index = owner.first + index as u32;
                                let (start, end) = unsafe { owner.span(index) };
                                Span::Ranges {
                                    owner,
                                    index,
                                    start,
                                    end,
                                    ranges: *ranges,
                                }
                            }
                        };
                    }
                    index -= count;
                }
            }
        };
        Some(View { span })
    }
}

impl<'d, R: Copy> View<'_, 'd, R> {
    pub fn len(&self) -> usize {
        match &self.span {
            Span::Contiguous { bytes, .. } => bytes.end - bytes.start,
            Span::Ranges { start, end, .. } => (*end - *start) as usize,
        }
    }

    pub fn project(mut self, range: ops::Range<usize>) -> Option<Self> {
        if range.start > range.end || range.end > self.len() {
            return None;
        }
        match &mut self.span {
            Span::Contiguous { bytes, .. } => {
                bytes.end = bytes.start + range.end;
                bytes.start += range.start;
            }
            Span::Ranges { start, end, .. } => {
                *end = *start + range.end as u32;
                *start += range.start as u32;
            }
        }
        Some(self)
    }

    pub fn try_project(self) -> Result<Option<Part<'d, R>>, rc::Error> {
        Ok(Some(match self.span {
            Span::Contiguous { owner, bytes } => {
                if bytes.is_empty() {
                    return Ok(None);
                }
                let bytes = unsafe { owner.as_ref().get_unchecked(bytes) };
                let owner = unsafe { owner.get_ref().try_view(bytes) }?;
                Part::Contiguous(unsafe { NonEmpty::assume(owner) })
            }
            Span::Ranges {
                owner,
                index,
                start,
                end,
                ranges,
            } => {
                if start == end {
                    return Ok(None);
                }
                Part::Ranges(
                    unsafe { owner.try_project(index, start as usize..end as usize) }?,
                    ranges,
                )
            }
        }))
    }
}

impl<R: Copy> AsRef<[u8]> for View<'_, '_, R> {
    fn as_ref(&self) -> &[u8] {
        match &self.span {
            Span::Contiguous { owner, bytes } => unsafe {
                owner.as_ref().get_unchecked(bytes.clone())
            },
            Span::Ranges {
                owner, start, end, ..
            } => unsafe {
                owner
                    .source()
                    .as_ref()
                    .get_unchecked(*start as usize..*end as usize)
            },
        }
    }
}
