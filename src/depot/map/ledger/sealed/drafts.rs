use std::{alloc::Layout, marker::PhantomData, mem, num::NonZero};

use crate::{
    alloc, depot,
    depot::map::{
        self, keyed,
        ledger::{
            Chain, Direct, Format, Parts, Prefix, Table, Tip,
            sealed::{modes::Source, stages::split},
        },
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreError {
    Plan(keyed::PlaneError),
    Allocation {
        layout: Layout,
        cause: alloc::Exhausted,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    Base(usize),
    Staged(usize),
}

impl Position {
    fn is_older(self, oldest: Self) -> bool {
        match (self, oldest) {
            (Self::Base(i), Self::Base(bound)) => i > bound,
            (Self::Base(_), Self::Staged(_)) => true,
            (Self::Staged(_), Self::Base(_)) => false,
            (Self::Staged(i), Self::Staged(bound)) => i < bound,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Length { first: usize, second: usize },
    Capacity { required: usize, limit: usize },
    Prefix { actual: usize, limit: usize },
    Entries { len: usize, limit: usize },
    Bytes { required: usize, limit: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Insert(Failure),
    Eviction(Position),
}

impl From<Failure> for Error {
    fn from(error: Failure) -> Self {
        Self::Insert(error)
    }
}

impl From<Prefix> for Failure {
    fn from(Prefix { actual, limit }: Prefix) -> Self {
        Self::Prefix { actual, limit }
    }
}

impl From<keyed::Full> for Failure {
    fn from(error: keyed::Full) -> Self {
        match error {
            keyed::Full::Entries { len, limit } => Self::Entries { len, limit },
            keyed::Full::Bytes { required, limit } => Self::Bytes { required, limit },
            keyed::Full::Length { first, second } => Self::Length { first, second },
        }
    }
}

trait Guard: Copy {
    type Error: From<Failure>;
    fn evict(self, at: Position) -> Result<(), Self::Error>;
}

impl Guard for () {
    type Error = Failure;

    fn evict(self, _: Position) -> Result<(), Failure> {
        Ok(())
    }
}

impl Guard for Position {
    type Error = Error;

    fn evict(self, at: Position) -> Result<(), Error> {
        if at.is_older(self) {
            Ok(())
        } else {
            Err(Error::Eviction(at))
        }
    }
}

#[derive(Clone, Copy)]
struct Tag {
    chain: Chain,
    flags: u8,
    indexed: bool,
}

#[derive(Clone, Copy)]
struct Start {
    first: u32,
    base: u32,
}

#[derive(Clone, Copy)]
struct Change {
    size: usize,
    start: Start,
}

pub struct Store {
    block: keyed::Journal<Start, Tag, Tip>,
}

pub struct Pair<F: Format<Mode = Direct>> {
    table: Table<F>,
    store: Store,
}

pub struct Draft<'a, F: Format<Mode = Direct>> {
    table: &'a mut Table<F>,
    store: &'a mut Store,
    change: Change,
}

pub struct Commit<'a, F: Format<Mode = Direct>> {
    table: &'a mut Table<F>,
    store: &'a mut Store,
}

pub struct Reservation<'a, F: Format<Mode = Direct>> {
    append: keyed::Append<'a, Tag, Tip>,
    owner: PhantomData<&'a mut Table<F>>,
    prefix: Option<u32>,
    exact: u32,
    change: &'a mut Change,
    next: Change,
}

impl Source for keyed::Lines<'_, Tag> {
    type Origin = usize;
    const RING: bool = false;

    fn matches<const N: usize>(self, at: NonZero<u32>, field: [&[u8]; N]) -> bool {
        self.record((at.get() - 1) as usize).slices::<N>() == field
    }

    fn start(self, at: NonZero<u32>) -> (Self::Origin, usize) {
        let len = self.len();
        (len, Self::age(len, at))
    }

    fn age(len: Self::Origin, at: NonZero<u32>) -> usize {
        len - at.get() as usize
    }

    fn older(self, at: NonZero<u32>, lane: usize) -> Option<NonZero<u32>> {
        let line = self.record((at.get() - 1) as usize);
        line.payload().chain.older(lane)
    }
}

impl<'a> keyed::Lines<'a, Tag> {
    fn record(self, index: usize) -> keyed::Line<'a, Tag> {
        Self::issued(unsafe { depot::raw::Proof::initialized((self, index)) })
    }
}

fn parts(line: keyed::Line<'_, Tag>) -> Parts<'_> {
    let [prefix, suffix] = line.slices();
    Parts {
        prefix: (prefix, &[]),
        suffix: (suffix, &[]),
        flags: line.payload().flags,
    }
}

impl Store {
    pub const WIDTH: usize = keyed::JournalPlan::<Start, Tag, Tip>::WIDTH;

    pub fn try_new(plan: map::Plan, bytes: u32) -> Result<Self, StoreError> {
        let plan = keyed::JournalPlan::try_new(plan, bytes).map_err(StoreError::Plan)?;
        let block = plan
            .try_allocate(Start {
                first: u32::MAX,
                base: 0,
            })
            .map_err(|cause| StoreError::Allocation {
                layout: plan.layout(),
                cause,
            })?;
        Ok(Self { block })
    }

    pub fn len(&self) -> usize {
        self.block.len()
    }

    pub fn is_empty(&self) -> bool {
        self.block.is_empty()
    }

    pub fn limits(&self) -> (usize, usize) {
        self.block.limits()
    }

    pub fn clear(&mut self) {
        if self.is_empty() {
            return;
        }
        let (records, mut index) = self.block.drain();
        for (i, tag) in (0..).zip(records) {
            tag.chain
                .remove(&mut index, NonZero::<u32>::MIN.saturating_add(i));
        }
    }
}

impl<F: Format<Mode = Direct>> Pair<F> {
    pub fn new(table: Table<F>, mut store: Store) -> Self {
        store.clear();
        Self { table, store }
    }

    pub fn capacity(&self) -> usize {
        self.table.capacity()
    }

    pub fn set_limit(&mut self, limit: usize) {
        self.discard();
        self.table.set_limit(limit);
    }

    pub fn draft(&mut self) -> Draft<'_, F> {
        self.store.block.header_mut().first = u32::MAX;
        Draft::new(&mut self.table, &mut self.store)
    }

    pub fn apply(&mut self) {
        Commit {
            table: &mut self.table,
            store: &mut self.store,
        }
        .apply();
    }

    pub fn discard(&mut self) {
        self.store.clear();
    }
}

impl<'a, F: Format<Mode = Direct>> Draft<'a, F> {
    pub fn new(table: &'a mut Table<F>, store: &'a mut Store) -> Self {
        store.clear();
        let change = Change {
            size: table.size(),
            start: Start { first: 0, base: 0 },
        };
        Self {
            table,
            store,
            change,
        }
    }

    pub fn header(&self) -> &F::Header {
        self.table.header()
    }

    pub fn limit(&self) -> usize {
        self.table.limit()
    }

    pub fn latest(&self, field: [&[u8]; 2], prefix: u32) -> Option<usize> {
        if !self.store.is_empty() {
            return None;
        }
        let source = self.table.read();
        let plane = self.table.block.view().cell::<1>();
        source.newest(plane, field, prefix, 0, source.head.live.len as usize)
    }

    pub fn base<const N: usize>(&self, field: [&[u8]; N], tag: u32, first: usize) -> Option<usize> {
        let source = self.table.read();
        let retained = source.head.live.len as usize - self.change.start.base as usize;
        let plane = self.table.block.view().cell::<N>();
        source.newest(plane, field, tag, first, retained)
    }

    pub fn staged<const N: usize>(
        &self,
        field: [&[u8]; N],
        tag: u32,
        first: usize,
    ) -> Option<usize> {
        let source = self.store.block.lines();
        let retained = source.len() - self.change.start.first as usize;
        let plane = self.store.block.cell::<N>();
        source.newest(plane, field, tag, first, retained)
    }

    pub fn relative(&self, index: usize) -> Option<usize> {
        (self.store.len() - self.change.start.first as usize).checked_add(index)
    }

    fn evict(&self, next: &mut Change) -> Position {
        let read = self.table.read();
        let len = read.head.live.len;
        if next.start.base < len {
            let index = len - next.start.base - 1;
            next.start.base += 1;
            next.size -= (read.relative(index).bytes() + F::CHARGE) as usize;
            return Position::Base(index as usize);
        }
        let index = next.start.first as usize;
        let line = self.store.block.lines().record(index);
        next.start.first += 1;
        next.size -= (line.bytes() + F::CHARGE) as usize;
        Position::Staged(index)
    }

    pub fn try_append<'b>(
        &'b mut self,
        input: [&'b [u8]; 2],
        prefix: Option<u32>,
        exact: u32,
    ) -> Result<Reservation<'b, F>, Failure> {
        self.reserve(input, prefix, exact, ())
    }

    pub fn try_admit<'b>(
        &'b mut self,
        input: [&'b [u8]; 2],
        [prefix, exact]: [u32; 2],
        oldest: Position,
    ) -> Result<Reservation<'b, F>, Error> {
        self.reserve(input, Some(prefix), exact, oldest)
    }

    fn reserve<'b, G: Guard>(
        &'b mut self,
        input: [&'b [u8]; 2],
        prefix: Option<u32>,
        exact: u32,
        guard: G,
    ) -> Result<Reservation<'b, F>, G::Error> {
        let [first, second] = input.map(<[u8]>::len);
        let required = (first + second)
            .checked_add(F::CHARGE as usize)
            .ok_or(Failure::Length { first, second })?;
        let limit = self.limit();
        let room = limit
            .checked_sub(required)
            .ok_or(Failure::Capacity { required, limit })?;
        let mut next = self.change;
        while next.size > room {
            guard.evict(self.evict(&mut next))?;
        }
        split::<F>(first).map_err(Failure::from)?;
        next.size += required;
        let append = self.store.block.try_append(input).map_err(Failure::from)?;
        Ok(Reservation {
            append,
            owner: PhantomData,
            prefix,
            exact,
            change: &mut self.change,
            next,
        })
    }

    pub fn finish(self) -> Commit<'a, F> {
        *self.store.block.header_mut() = self.change.start;
        Commit {
            table: self.table,
            store: self.store,
        }
    }

    pub fn rollback(self) {
        self.store.clear();
    }
}

impl<F: Format<Mode = Direct>> Reservation<'_, F> {
    pub fn commit(mut self, flags: u8) {
        let at = NonZero::<u32>::MIN.saturating_add(self.append.ordinal());
        let input = self.append.input();
        let (lines, cells) = self.append.parts_mut();
        let chain = Chain::bind(lines, cells, at, input, self.prefix, self.exact);
        for lane in 0..2 {
            if let Some(prior) = chain.older(lane) {
                let tag = keyed::Append::issued(unsafe {
                    depot::raw::Proof::initialized((&mut self.append, (prior.get() - 1) as usize))
                });
                tag.chain.retire(lane);
            }
        }
        self.append.commit(Tag {
            chain,
            flags: flags & (u8::MAX >> (F::BITS - 24)),
            indexed: self.prefix.is_some(),
        });
        *self.change = self.next;
    }
}

impl<F: Format<Mode = Direct>> Commit<'_, F> {
    pub fn fields(&self) -> impl DoubleEndedIterator<Item = Parts<'_>> {
        self.store.block.lines().iter().map(parts)
    }

    pub fn apply(self) {
        let count = self.store.len();
        let start = self.store.block.header_mut();
        if start.first as usize >= count {
            return;
        }
        let first = mem::replace(&mut start.first, u32::MAX);
        let mut edit = self.table.edit();
        edit.trim::<true>(start.base);
        for line in self.store.block.lines().iter().skip(first as usize) {
            let tag = line.payload();
            let [prefix, exact] = tag.chain.tags;
            edit.append(
                line.slices(),
                tag.indexed.then_some(prefix),
                exact,
                tag.flags,
                line.bytes(),
            );
        }
    }

    pub fn rollback(self) {
        self.store.clear();
    }
}
