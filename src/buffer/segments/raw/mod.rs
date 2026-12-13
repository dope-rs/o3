mod cursor;
mod cut;
mod data;
mod header;
mod iter;
mod lane;
mod part;
mod progress;

use crate::{
    alloc, base,
    buffer::{
        self, hold,
        hold::ranges::Error,
        resident,
        segments::{self, Count, ranges},
        storage::{self, inline},
    },
    mem::{self, Rejected, rc, slot},
};
use std::{
    collections::TryReserveError,
    convert::Infallible,
    marker::PhantomData,
    mem::take,
    num::NonZero,
    ops::{self, ControlFlow},
    ptr,
};

pub use cursor::Cursor;
pub(in crate::buffer::segments) use cursor::Saved;
pub use cut::Cut;
use cut::{Boundary, Prefix, Selection};
pub use data::Data;
pub use header::Header;
pub(in crate::buffer::segments) use header::Space;
use header::{Descriptor, Logical, Measure, Published, Row, Suffix, Total, Totals};
pub use iter::Iter;
pub use lane::Lane;
use lane::{Bound, Live, Occupied, State};
pub use part::Part;
use part::{add_charge, charge, charge_key, release_key};
pub(super) use progress::Progress;
use progress::{Claim, Detached, Front, Held, Walk, into_inline};

type Run<'d> = storage::NonEmpty<storage::Shared<resident::State<'d>>>;
type Frozen<'a, 'd, N> =
    base::Either<Run<'d>, buffer::raw::Input<mem::raw::Owner<ranges::Header<'d>>, Spans<'a, N>>>;
type Plain<'d> = Header<Run<'d>>;
type Ranged<'d> = Header<Part<'d>, NonZero<u32>>;

type Owners<'a, 'd, N> = (Option<Data<'d>>, Frozen<'a, 'd, N>);
type Counts = (NonZero<usize>, NonZero<u32>, NonZero<u32>);

#[derive(Debug)]
pub struct Page<'a, 'd, N>(Owners<'a, 'd, N>, Counts);

impl<'a, 'd, N> Page<'a, 'd, N> {
    pub fn as_parts(&self) -> (&Owners<'a, 'd, N>, &Counts) {
        (&self.0, &self.1)
    }

    pub fn into_parts(self) -> (Owners<'a, 'd, N>, Counts) {
        (self.0, self.1)
    }
}

#[derive(Debug)]
pub struct Spans<'a, N>(&'a [(N, N)]);

impl<'a, N> Spans<'a, N> {
    pub fn split_first(self) -> (&'a (N, N), &'a [(N, N)]) {
        let (head, rest) = unsafe { self.0.split_at_unchecked(1) };
        (&head[0], rest)
    }
}

type Set<'a, 'p, N> = hold::raw::Set<'a, &'p mut storage::Owned, N>;

pub struct Selected<'a, 'p, N>(Set<'a, 'p, N>);

impl<'a, 'p, N: buffer::raw::Length> TryFrom<Set<'a, 'p, N>> for Selected<'a, 'p, N> {
    type Error = Rejected<Set<'a, 'p, N>, base::Zero>;

    fn try_from(set: Set<'a, 'p, N>) -> Result<Self, Self::Error> {
        if set.is_empty() {
            return Err(Rejected::new(set, base::Zero));
        }
        Ok(Self(set))
    }
}

#[derive(Default)]
pub struct Partition {
    end: u16,
    ranges: Vec<(u16, u16)>,
}

impl Partition {
    pub fn count(&self) -> usize {
        self.ranges.len().max(usize::from(self.end != 0))
    }

    pub fn try_push<E: From<Error<u16>> + From<TryReserveError>>(
        &mut self,
        end: u16,
        spare: &mut Vec<(u16, u16)>,
    ) -> Result<(), E> {
        let start = self.end;
        if end < start {
            return Err(Error::Order {
                index: self.count() as u32,
                start,
                end,
            }
            .into());
        }
        if start != 0 && end != start {
            if self.ranges.is_empty() {
                spare.clear();
                spare.try_reserve_exact(2)?;
                spare.push((0, start));
                self.ranges = take(spare);
            } else {
                self.ranges.try_reserve(1)?;
            }
            self.ranges.push((start, end));
        }
        self.end = end;
        Ok(())
    }

    pub fn clear(&mut self, spare: &mut Vec<(u16, u16)>) {
        self.end = 0;
        if !self.ranges.is_empty() {
            self.ranges.clear();
            *spare = take(&mut self.ranges);
        }
    }

    fn try_length(&self, expected: usize) -> Result<(), Error<u16>> {
        let actual = usize::from(self.end);
        if actual != expected && (actual != 0 || expected > u16::MAX as usize) {
            return Err(Error::Length { expected, actual });
        }
        Ok(())
    }

    pub fn try_bind<'a, 'p>(
        &'a self,
        page: &'p mut storage::Owned,
        single: &'a mut [(u16, u16); 1],
    ) -> Result<Selected<'a, 'p, u16>, Error<u16>> {
        let len = page.len();
        self.try_length(len)?;
        if len == 0 {
            return Err(Error::Order {
                index: 0,
                start: 0,
                end: 0,
            });
        }
        let ranges = if self.ranges.is_empty() {
            *single = [(0, len as u16)];
            &single[..]
        } else {
            &self.ranges
        };
        Ok(Selected(unsafe { Set::from_parts(page, ranges, len) }))
    }

    pub fn try_retain<'d, E: From<Error<u16>> + From<alloc::Error>>(
        &self,
        page: storage::Shared,
    ) -> Result<Option<Data<'d>>, E> {
        let page = storage::Shared::<resident::State<'d>>::from(page);
        let len = page.len();
        self.try_length(len)?;
        if self.ranges.is_empty() {
            return Ok(Data::new(page));
        }
        let ranges = unsafe { hold::raw::Set::from_parts(page, &self.ranges, len) };
        Ok(ranges.try_retain().map_err(Rejected::discard)?)
    }
}

struct Proper<S> {
    source: S,
    amount: NonZero<usize>,
}

pub struct Inbox<'d>(mem::raw::Owner<Plain<'d>>);

impl<'d> Inbox<'d> {
    pub fn try_new(plan: super::Plan) -> Result<Self, alloc::Error> {
        Ok(Self(Plain::try_new(plan)?))
    }

    pub fn capacity(&self) -> super::Plan {
        self.0.capacity()
    }

    pub fn try_open(&self) -> Result<Lane<'d, mem::raw::Owner<Plain<'d>>, true>, rc::Error> {
        Ok(Lane {
            root: self.0.try_clone()?,
            live: None,
            life: PhantomData,
        })
    }
}

const _: () = assert!(size_of::<Inbox<'static>>() == size_of::<usize>());

pub struct Normalize<'d, R: Copy = ()> {
    source: Option<Data<'d, (), R>>,
    progress: Progress,
}

impl<'d, R: Copy> From<Option<Data<'d, (), R>>> for Normalize<'d, R> {
    fn from(source: Option<Data<'d, (), R>>) -> Self {
        Self {
            source,
            progress: Progress::Input,
        }
    }
}

/// A segment partition which retains its pool only while it contains bytes.
#[derive(Debug)]
pub struct Retained<'d, const IMPORT: bool = false> {
    held: Option<Held<Run<'d>>>,
}

const _: () = assert!(size_of::<Held<Run<'static>>>() == 2 * size_of::<usize>());

impl<const IMPORT: bool> Default for Retained<'_, IMPORT> {
    fn default() -> Self {
        Self::new()
    }
}

const _: () = {
    assert!(size_of::<Retained<'static>>() == 2 * size_of::<usize>());
    assert!(size_of::<Retained<'static, true>>() == 2 * size_of::<usize>());
};

impl<'d, R: Copy> Normalize<'d, R> {
    pub fn try_finish(
        source: &mut Option<Data<'d, (), R>>,
        parts: &Count,
    ) -> Result<storage::Shared<resident::State<'d>>, storage::AllocError> {
        let mut progress = Progress::Input;
        loop {
            let step = unsafe { progress.try_step::<false>(source, NonZero::<usize>::MAX, parts) }?;
            if let ControlFlow::Break(output) = step {
                return Ok(output);
            }
        }
    }

    pub fn try_step<const RETAIN: bool>(
        &mut self,
        budget: NonZero<usize>,
        parts: &Count,
    ) -> Result<ControlFlow<storage::Shared<resident::State<'d>>, ()>, storage::AllocError> {
        // SAFETY: these private fields remain one unchanged normalization.
        unsafe {
            self.progress
                .try_step::<RETAIN>(&mut self.source, budget, parts)
        }
    }
}

fn length(bound: Option<Bound<'_, Run<'_>>>) -> usize {
    bound.map_or(0, |value| value.len().get())
}

fn counts(bound: Option<Bound<'_, Run<'_>>>) -> (Count, usize) {
    bound.as_ref().map_or((Count::EMPTY, 0), Bound::usage)
}

fn chunks<'a, 'd>(bound: Option<Bound<'a, Run<'d>>>) -> Cursor<'a, 'd, Infallible> {
    bound.map_or_else(Cursor::empty, Cursor::plain)
}

impl<'d, const IMPORT: bool> Retained<'d, IMPORT> {
    pub const fn new() -> Self {
        Self { held: None }
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_none()
    }

    fn bound(&self) -> Option<Bound<'_, Run<'d>>> {
        self.held.as_ref().map(Bound::from)
    }

    pub fn len(&self) -> usize {
        length(self.bound())
    }

    pub fn count(&self) -> Count {
        counts(self.bound()).0
    }

    pub fn usage(&self) -> segments::Plan {
        let (count, chains) = counts(self.bound());
        segments::Plan {
            segments: count.into_raw() as usize,
            chains,
        }
    }

    pub fn chunks(&self) -> Cursor<'_, 'd, Infallible> {
        chunks(self.bound())
    }

    pub fn copy_prefix<const CAP: usize, L: buffer::raw::Length>(
        &mut self,
        bytes: &mut inline::Bytes<CAP, L>,
    ) {
        lane::Retirement::copy(&mut self.held, bytes);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JoinError {
    Foreign,
    Segments(segments::Error),
}

impl From<segments::Error> for JoinError {
    fn from(error: segments::Error) -> Self {
        Self::Segments(error)
    }
}

impl<'d> Held<Run<'d>> {
    fn admit(&self, root: &Plain<'d>) -> Result<(), JoinError> {
        if ptr::eq(&*self.root, root) {
            Ok(())
        } else {
            Err(JoinError::Foreign)
        }
    }
}

impl<'d> Retained<'d> {
    fn held(root: mem::raw::Owner<Plain<'d>>, key: Live) -> Self {
        Self {
            held: Some(Held { root, key }),
        }
    }

    pub fn take(&mut self) -> Option<Data<'d, Infallible, Infallible>> {
        Some(Data {
            state: State::Plain(self.held.take()?),
        })
    }

    pub fn try_move(
        &mut self,
        target: &mut Retained<'d, true>,
        first: &Inbox<'d>,
        limit: usize,
    ) -> Result<usize, segments::Error> {
        match NonZero::new(limit) {
            Some(limit) => lane::Import::try_move(self, target, first, limit),
            None => Ok(0),
        }
    }

    pub fn try_join(&mut self, source: &mut Self) -> Result<(), JoinError> {
        let mut place = unsafe { slot::raw::Guard::occupied(&mut source.held) }.into_uninit();
        let held = unsafe { place.get_mut().assume_init_mut() };
        let Some(right) = held else {
            return Ok(());
        };
        let Some(left) = &mut self.held else {
            self.held = held.take();
            return Ok(());
        };
        right.admit(&left.root)?;
        unsafe { lane::join_plain(left, slot::raw::Guard::occupied(right)) }?;
        place.insert(None).detach();
        Ok(())
    }
}

pub struct View<'a, 'd, R: Copy = ()> {
    span: Span<'a, 'd, R>,
}

enum Span<'a, 'd, R: Copy> {
    Contiguous(buffer::View<'a, storage::Shared<resident::State<'d>>>),
    Ranges(ranges::Clip<'a, 'd>, R),
}

impl<'d, R: Copy> View<'_, 'd, R> {
    pub fn len(&self) -> usize {
        match &self.span {
            Span::Contiguous(view) => view.len(),
            Span::Ranges(clip, _) => clip.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn project(mut self, range: ops::Range<usize>) -> Option<Self> {
        match &mut self.span {
            Span::Contiguous(view) => *view = view.get(range)?,
            Span::Ranges(clip, _) => clip.project(range).ok()?,
        }
        Some(self)
    }

    pub fn try_project(self) -> Result<Option<Part<'d, R>>, rc::Error> {
        match self.span {
            Span::Contiguous(view) => storage::NonEmpty::try_new(view)
                .ok()
                .map(|view| view.try_retain().map(Part::Contiguous))
                .transpose(),
            Span::Ranges(clip, ranges) => {
                Ok(clip.try_project()?.map(|owner| Part::Ranges(owner, ranges)))
            }
        }
    }
}

impl<R: Copy> AsRef<[u8]> for View<'_, '_, R> {
    fn as_ref(&self) -> &[u8] {
        match &self.span {
            Span::Contiguous(view) => view.as_slice(),
            Span::Ranges(clip, _) => clip.as_ref(),
        }
    }
}

impl<'a, 'd, R: Copy> View<'a, 'd, R> {
    pub fn new<I: Copy>(source: &'a mut Data<'d, I, R>, mut index: usize) -> Option<Self> {
        let span = match &source.state {
            State::Contiguous { owner, .. } => {
                if index != 0 {
                    return None;
                }
                Span::Contiguous(buffer::View::new(owner.as_inner()))
            }
            State::Ranges { owner, ranges } => {
                Span::Ranges(ranges::Clip::new(owner, index).ok()?, *ranges)
            }
            State::Plain(held) => {
                Span::Contiguous(buffer::View::new(held.nodes().nth(index)?.as_inner()))
            }
            State::Ranged(held, ranges) => {
                let mut nodes = held.nodes();
                loop {
                    match nodes.next()? {
                        Part::Contiguous(owner) => {
                            if index == 0 {
                                break Span::Contiguous(buffer::View::new(owner.as_inner()));
                            }
                            index -= 1;
                        }
                        Part::Ranges(owner, _) => match ranges::Clip::new(owner, index) {
                            Ok(clip) => break Span::Ranges(clip, *ranges),
                            Err(left) => index = left,
                        },
                    }
                }
            }
        };
        Some(Self { span })
    }
}
