use std::{borrow::Borrow, iter, num::NonZero, ops, ptr};

use crate::{
    buffer::{raw, resident, segments::{self, scatter::raw::Position}, storage::NonEmpty},
    depot::arena::{linked, linked::slots},
    mem::rc,
};

use super::{Part, Sequence, SequenceState, Source, State, chain, pool, ranges};

enum Current<'a, 'd> {
    Contiguous(Option<&'a [u8]>),
    Ranges(ranges::Iter<'a, 'd, true>),
}

impl<'a, 'd> Current<'a, 'd> {
    fn part(part: &'a Part<'d>) -> Self {
        match part {
            Part::Contiguous(owner) => Self::Contiguous(Some(owner.as_ref())),
            Part::Ranges(owner) => Self::Ranges(owner.iter::<true>()),
        }
    }

    fn next(&mut self) -> Option<&'a [u8]> {
        match self {
            Self::Contiguous(bytes) => bytes.take(),
            Self::Ranges(ranges) => ranges.next(),
        }
    }
}

pub struct Segments<'a, 'd> {
    source: &'a Source<'d>,
    node: *const (),
    range: u32,
}

impl<'a, 'd> Segments<'a, 'd> {
    fn new(source: &'a Source<'d>) -> Self {
        match &source.state {
            State::Empty | State::Contiguous(_) => Self { source, node: ptr::null(), range: 0 },
            State::Ranges(owner) => Self { source, node: ptr::null(), range: owner.first_index() },
            State::Node(chain) => Self::linked(source, chain),
            State::Mixed(chain) => Self::linked(source, chain),
            State::Prepared(partition) => {
                let node = match partition.head().get() {
                    // SAFETY: this immutable partition retains its initialized head in this root.
                    Some(index) => ptr::from_ref(unsafe { partition.root().nodes.slot(index) }).cast(),
                    None => ptr::null(),
                };
                Self { source, node, range: 0 }
            }
        }
    }

    fn linked<const MANY: bool>(source: &'a Source<'d>, chain: &'a chain::Chain<'d, MANY>) -> Self {
        // SAFETY: this original source retains the initialized head in its exact root.
        let node = unsafe { chain.handle.header().nodes.slot(chain.head().raw()) };
        let range = Self::first_range(unsafe { &*node.value_ptr() });
        Self { source, node: ptr::from_ref(node).cast(), range }
    }

    fn first_range(part: &Part<'_>) -> u32 {
        match part {
            Part::Contiguous(_) => 0,
            Part::Ranges(owner) => owner.first_index(),
        }
    }

    fn next_node(&mut self, node: &'a slots::Node<Part<'d>>) {
        self.node = match &self.source.state {
            State::Mixed(chain) => match node.next::<()>().get() {
                // SAFETY: the immutable partition keeps this successor live in the same root.
                Some(index) => ptr::from_ref(unsafe { chain.handle.header().nodes.slot(index) }).cast(),
                None => ptr::null(),
            },
            _ => ptr::null(),
        };
        // SAFETY: only Node/Mixed call this method, and only their typed root installs node.
        if let Some(node) = unsafe { self.node.cast::<slots::Node<Part<'d>>>().as_ref() } {
            // SAFETY: the same source borrow retains this initialized successor.
            self.range = Self::first_range(unsafe { &*node.value_ptr() });
        }
    }
}

impl<'a, 'd> Iterator for Segments<'a, 'd> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        if let State::Prepared(partition) = &self.source.state {
            // SAFETY: private construction and this unchanged Source variant bind node
            // to this exact contiguous store; only its own successors replace it.
            let node = unsafe {
                self.node.cast::<slots::Node<NonEmpty<resident::Shared<'d>>>>().as_ref()
            }?;
            let owner: &'a NonEmpty<resident::Shared<'d>> = unsafe { &*node.value_ptr() };
            self.node = match node.next::<()>().get() {
                Some(index) => ptr::from_ref(unsafe { partition.root().nodes.slot(index) }).cast(),
                None => ptr::null(),
            };
            return Some(owner.as_ref());
        }
        loop {
            // SAFETY: Prepared returned above. Only Node/Mixed install a nonnull
            // address here, always from their exact typed store and retained partition.
            if let Some(node) = unsafe { self.node.cast::<slots::Node<Part<'d>>>().as_ref() } {
                // SAFETY: construction and next_node retain this source's initialized slot.
                let part: &'a Part<'d> = unsafe { &*node.value_ptr() };
                match part {
                    Part::Contiguous(owner) => {
                        self.next_node(node);
                        return Some(owner.as_ref());
                    }
                    Part::Ranges(owner) => {
                        // SAFETY: range starts in this exact owner and only next advances it.
                        if let Some(bytes) = unsafe { owner.next::<false>(&mut self.range) } {
                            return Some(bytes);
                        }
                        self.next_node(node);
                    }
                }
            } else {
                return match &self.source.state {
                    State::Empty | State::Node(_) | State::Mixed(_) | State::Prepared(_) => None,
                    State::Contiguous(owner) if self.range == 0 => {
                        self.range = 1;
                        Some(owner.as_ref())
                    }
                    State::Contiguous(_) => None,
                    // SAFETY: this index is initialized from this same retained owner.
                    State::Ranges(owner) => unsafe { owner.next::<false>(&mut self.range) },
                };
            }
        }
    }
}

impl iter::FusedIterator for Segments<'_, '_> {}

#[derive(Clone)]
pub struct Contiguous<'a, 'd>(linked::Iter<'a, NonEmpty<resident::Shared<'d>>>);

impl<'a, 'd> Contiguous<'a, 'd> {
    pub(super) fn new(parts: linked::Iter<'a, NonEmpty<resident::Shared<'d>>>) -> Self {
        Self(parts)
    }
}

impl<'a> Iterator for Contiguous<'a, '_> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        Some(self.0.next()?.as_ref())
    }
}

impl iter::FusedIterator for Contiguous<'_, '_> {}

impl<'d> Sequence<'d> {
    pub fn contiguous(&self) -> Option<&[u8]> {
        match &self.state {
            SequenceState::Empty => Some(&[]),
            SequenceState::Contiguous(owner) => Some(owner.as_ref()),
            SequenceState::Prepared(_) => None,
        }
    }

    pub fn segments(&self) -> segments::Chunks<'_, Contiguous<'_, 'd>> {
        match &self.state {
            SequenceState::Empty => segments::Chunks::One(None),
            SequenceState::Contiguous(owner) => segments::Chunks::One(Some(owner.as_ref())),
            SequenceState::Prepared(partition) => segments::Chunks::Many(partition.segments()),
        }
    }
}

impl<'d> Source<'d> {
    pub fn segments(&self) -> Segments<'_, 'd> {
        Segments::new(self)
    }

    pub fn runs(&self) -> Cursor<'_, 'd> {
        Cursor::new(self)
    }

    pub fn try_slice(&self, bytes: &[u8]) -> Result<Option<Self>, rc::Error> {
        if bytes.is_empty() {
            return Ok(Some(Self { state: State::Empty }));
        }
        match &self.state {
            State::Empty => Ok(None),
            State::Contiguous(owner) => retain_contiguous(owner, bytes),
            State::Ranges(owner) => retain_ranges(owner, bytes),
            State::Node(chain) => retain_part(chain.front(), bytes),
            State::Prepared(partition) => {
                // SAFETY: this immutable partition retains its complete typed node chain.
                for owner in unsafe { partition.parts_from(partition.head()) } {
                    let selected = retain_contiguous(owner, bytes)?;
                    if selected.is_some() {
                        return Ok(selected);
                    }
                }
                Ok(None)
            }
            State::Mixed(chain) => {
                // SAFETY: this borrow retains the complete partition from its head.
                let parts = unsafe { chain.parts_from(chain.head()) };
                for part in parts {
                    let selected = retain_part(part, bytes)?;
                    if selected.is_some() {
                        return Ok(selected);
                    }
                }
                Ok(None)
            }
        }
    }
}

fn retain_part<'d>(part: &Part<'d>, bytes: &[u8]) -> Result<Option<Source<'d>>, rc::Error> {
    match part {
        Part::Contiguous(owner) => retain_contiguous(owner, bytes),
        Part::Ranges(owner) => retain_ranges(owner, bytes),
    }
}

pub(super) fn selection(source: &[u8], bytes: &[u8]) -> Option<ops::Range<usize>> {
    let start = (bytes.as_ptr() as usize).checked_sub(source.as_ptr() as usize)?;
    let end = start.checked_add(bytes.len())?;
    if end > source.len() {
        return None;
    }
    Some(start..end)
}

fn retain_contiguous<'d>(
    owner: &NonEmpty<resident::Shared<'d>>,
    bytes: &[u8],
) -> Result<Option<Source<'d>>, rc::Error> {
    let Some(range) = selection(owner.as_ref(), bytes) else {
        return Ok(None);
    };
    // SAFETY: selection admitted this nonempty range in the retained source.
    let bytes = unsafe { raw::range(owner.as_ref().as_ptr(), range.start, bytes.len()) };
    let owner = unsafe { owner.get_ref().try_view(bytes)? };
    Ok(Some(Source {
        // SAFETY: the selected slice is nonempty and the same owner retains it.
        state: State::Contiguous(unsafe { NonEmpty::assume(owner) }),
    }))
}

fn retain_ranges<'d>(
    owner: &ranges::Owned<'d>,
    bytes: &[u8],
) -> Result<Option<Source<'d>>, rc::Error> {
    Ok(match owner.try_slice(bytes)? {
        Some(owner) => Some(Source { state: State::Ranges(owner) }),
        None => None,
    })
}

enum Parts<'a, 'd> {
    Mixed(linked::Iter<'a, Part<'d>>),
    Contiguous(linked::Iter<'a, NonEmpty<resident::Shared<'d>>>),
}

pub struct Cursor<'a, 'd> {
    ranges: Option<ranges::Iter<'a, 'd, true>>,
    parts: Option<Parts<'a, 'd>>,
    current: &'a [u8],
    remaining: usize,
}

impl<'a, 'd> Cursor<'a, 'd> {
    fn new(source: &'a Source<'d>) -> Self {
        let (current, ranges, parts, remaining) = match &source.state {
            State::Empty => return Self::empty(),
            State::Contiguous(owner) => (owner.as_ref(), None, None, owner.len().get()),
            State::Ranges(owner) => (&[][..], Some(owner.iter::<true>()), None, owner.len()),
            State::Node(chain) => match chain.front() {
                Part::Contiguous(owner) => (owner.as_ref(), None, None, owner.len().get()),
                Part::Ranges(owner) => (&[][..], Some(owner.iter::<true>()), None, owner.len()),
            },
            State::Mixed(chain) => (
                &[][..],
                None,
                // SAFETY: the head begins this immutably retained live partition.
                Some(Parts::Mixed(unsafe { chain.parts_from(chain.head()) })),
                chain.totals().len,
            ),
            State::Prepared(partition) => return Self::from_partition(partition),
        };
        let mut cursor = Self { ranges, parts, current, remaining };
        if cursor.current.is_empty() {
            cursor.current = cursor.next_run();
        }
        cursor
    }

    fn from_partition<H>(
        partition: &'a pool::Partition<NonEmpty<resident::Shared<'d>>, (), H>,
    ) -> Self
    where
        H: Borrow<pool::Header<NonEmpty<resident::Shared<'d>>>>,
    {
        let mut cursor = Self {
            // SAFETY: the immutable partition retains its exact typed chain and byte sum.
            parts: Some(Parts::Contiguous(unsafe { partition.parts_from(partition.head()) })),
            remaining: partition.len(),
            ..Self::empty()
        };
        cursor.current = cursor.next_run();
        cursor
    }

    fn empty() -> Self {
        Self { ranges: None, parts: None, current: &[], remaining: 0 }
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
            if let Some(ranges) = self.ranges.as_mut() {
                if let Some(bytes) = ranges.next() {
                    return bytes;
                }
                self.ranges = None;
            }
            let Some(parts) = self.parts.as_mut() else {
                return &[];
            };
            let part = match parts {
                Parts::Contiguous(parts) => {
                    return match parts.next() {
                        Some(owner) => owner.as_ref(),
                        None => &[],
                    };
                }
                Parts::Mixed(parts) => match parts.next() {
                    Some(part) => part,
                    None => return &[],
                },
            };
            match part {
                Part::Contiguous(owner) => return owner.as_ref(),
                Part::Ranges(owner) => self.ranges = Some(owner.iter::<true>()),
            }
        }
    }

    fn advance_bytes(&mut self, cap: usize) -> &'a [u8] {
        let len = cap.min(self.current.len());
        let (bytes, suffix) = self.current.split_at(len);
        self.remaining -= len;
        self.current = if suffix.is_empty() { self.next_run() } else { suffix };
        bytes
    }
}

impl<'a> Iterator for Cursor<'a, '_> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        Some(self.advance_bytes(usize::MAX))
    }
}

impl iter::FusedIterator for Cursor<'_, '_> {}

// SAFETY: the immutable source retains every range and its exact byte total.
unsafe impl<'d> raw::Chunks for Source<'d> {
    type Cursor<'a> = Cursor<'a, 'd> where Self: 'a;

    fn len(&self) -> usize {
        Source::len(self)
    }

    fn chunks(&self) -> Self::Cursor<'_> {
        Cursor::new(self)
    }
}

// SAFETY: this partition's private construction binds its exact root, live chain
// and byte total for the whole borrow, whether the original root is owned or borrowed.
unsafe impl<'d, H> raw::Chunks for pool::Partition<NonEmpty<resident::Shared<'d>>, (), H>
where
    H: Borrow<pool::Header<NonEmpty<resident::Shared<'d>>>>,
{
    type Cursor<'a> = Cursor<'a, 'd> where Self: 'a;

    fn len(&self) -> usize {
        pool::Partition::len(self)
    }

    fn chunks(&self) -> Self::Cursor<'_> {
        Cursor::from_partition(self)
    }
}

// SAFETY: a positive remainder always retains a nonempty current run. Consuming
// a run installs the next one before another advance can observe this cursor.
unsafe impl<'a> raw::Scatter<'a> for Cursor<'a, '_> {
    fn remaining(&self) -> usize {
        Cursor::remaining(self)
    }

    unsafe fn advance<const MAX: usize>(&mut self, cap: NonZero<usize>) -> raw::Chunk<'a, MAX> {
        let bytes = self.advance_bytes(cap.get());
        // SAFETY: current was nonempty; the admitted cap bounds the exact prefix
        // by MAX, and both slices remain borrowed from the same immutable source.
        unsafe { raw::Chunk::new(bytes) }
    }
}

impl<'d> Source<'d> {
    /// # Safety
    /// Position is fresh or belongs to this exact source after completed prefix
    /// rebases. Surviving nodes, ranges and bytes are unchanged. Offset is below
    /// len for a nonempty source; an empty source admits only offset zero.
    pub unsafe fn resume<'a>(
        &'a self,
        position: &mut Position,
        offset: usize,
    ) -> Cursor<'a, 'd> {
        if offset < position.start {
            *position = Position::new();
        }
        let mut parts = None;
        let (mut current, len) = match &self.state {
            State::Empty => return Cursor::empty(),
            State::Contiguous(owner) => {
                *position = Position::new();
                (Current::Contiguous(Some(owner.as_ref())), owner.len().get())
            }
            State::Ranges(owner) => {
                position.index = slots::Index::NONE;
                if position.range == u32::MAX {
                    position.range = owner.first_index();
                    position.start = 0;
                }
                // SAFETY: the saved member remains in this exact retained range sequence.
                (Current::Ranges(unsafe { owner.iter_from::<true>(position.range) }), owner.len())
            }
            State::Node(chain) => {
                let part = chain.front();
                let current = match part {
                    Part::Contiguous(owner) => Current::Contiguous(Some(owner.as_ref())),
                    Part::Ranges(owner) => {
                        let index = if position.range == u32::MAX {
                            owner.first_index()
                        } else {
                            position.range
                        };
                        // SAFETY: the saved range belongs to this same retained single node.
                        Current::Ranges(unsafe { owner.iter_from::<true>(index) })
                    }
                };
                (current, part.len())
            }
            State::Mixed(chain) => {
                if position.index == slots::Index::NONE {
                    position.index = chain.head();
                }
                // SAFETY: a fresh or rebased checkpoint names this chain's live suffix.
                let mut rest = unsafe { chain.parts_from(position.index) };
                let Some(part) = rest.next() else {
                    return Cursor::empty();
                };
                let current = match part {
                    Part::Contiguous(owner) => Current::Contiguous(Some(owner.as_ref())),
                    Part::Ranges(owner) => {
                        let index = if position.range == u32::MAX {
                            owner.first_index()
                        } else {
                            position.range
                        };
                        // SAFETY: the saved range belongs to this same retained part.
                        Current::Ranges(unsafe { owner.iter_from::<true>(index) })
                    }
                };
                parts = Some(Parts::Mixed(rest));
                (current, chain.totals().len)
            }
            State::Prepared(partition) => {
                if position.index == slots::Index::NONE {
                    position.index = partition.head();
                }
                // SAFETY: this fresh or rebased checkpoint belongs to the same typed partition.
                let mut rest = unsafe { partition.parts_from(position.index) };
                let Some(owner) = rest.next() else {
                    return Cursor::empty();
                };
                parts = Some(Parts::Contiguous(rest));
                (Current::Contiguous(Some(owner.as_ref())), partition.len())
            }
        };
        loop {
            let range = match &current {
                Current::Contiguous(_) => u32::MAX,
                Current::Ranges(ranges) => ranges.position(),
            };
            if let Some(bytes) = current.next() {
                let skip = offset - position.start;
                if skip < bytes.len() {
                    position.range = range;
                    return Cursor {
                        ranges: match current {
                            Current::Contiguous(_) => None,
                            Current::Ranges(ranges) => Some(ranges),
                        },
                        parts,
                        // SAFETY: the containing run admits this nonempty exact suffix.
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
                    Parts::Mixed(rest) => {
                        let Some((index, part)) = rest.next_with_index() else {
                            return Cursor::empty();
                        };
                        (index, Current::part(part))
                    }
                    Parts::Contiguous(rest) => {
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
