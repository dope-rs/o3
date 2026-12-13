use std::{mem, num::NonZero};

use crate::{
    alloc::Blank,
    depot::map::{
        self,
        keyed::{Cell, Cells, Halves, Key, Probe},
        ledger::{
            Entry, Format, Pending,
            sealed::{cursor::Cursor, rows::Read},
        },
    },
};

const RETIRED: u32 = 1 << 31;
type Indexed<'a, 'b> = Option<(&'a mut Halves<'b, Option<Tip>>, Chain)>;

pub trait Sealed {}

pub trait Mode: Sealed + Copy {
    type Link: Blank + Copy;
    type Index: Blank + Copy;
    type Pending: Default;
    const ARENAS: usize;
    fn indexed<'a, 'b>(
        index: &'a mut Halves<'b, Self::Index>,
        chain: Self::Link,
    ) -> Indexed<'a, 'b>;
}

#[derive(Clone, Copy)]
pub enum Staged {}

impl Sealed for Staged {}

impl Mode for Staged {
    type Link = ();
    type Index = ();
    type Pending = Pending;
    const ARENAS: usize = 2;

    fn indexed<'a, 'b>(_: &'a mut Halves<'b, ()>, _: ()) -> Indexed<'a, 'b> {
        None
    }
}

#[derive(Clone, Copy)]
pub enum Direct {}

impl Sealed for Direct {}

impl Mode for Direct {
    type Link = Chain;
    type Index = Option<Tip>;
    type Pending = ();
    const ARENAS: usize = 1;

    fn indexed<'a, 'b>(index: &'a mut Halves<'b, Option<Tip>>, chain: Chain) -> Indexed<'a, 'b> {
        Some((index, chain))
    }
}

impl Chain {
    pub(super) fn remove(self, index: &mut Halves<'_, Option<Tip>>, at: NonZero<u32>) {
        let halves = index.split();
        for ((mut half, tag), prior) in halves.into_iter().zip(self.tags).zip(self.older) {
            if prior & RETIRED == 0 {
                half.remove(Tip { tag, at });
            }
        }
    }
}

#[derive(Clone, Copy)]
pub struct Chain {
    pub(super) tags: [u32; 2],
    older: [u32; 2],
}

impl Blank for Chain {
    const BLANK: Self = Self {
        tags: [0; 2],
        older: [0; 2],
    };
}

#[derive(Clone, Copy)]
pub struct Tip {
    tag: u32,
    at: NonZero<u32>,
}

impl Cell for Tip {
    fn home(&self) -> u64 {
        u64::from(self.tag)
    }
}

impl Probe<Tip> for Tip {
    fn hash(self) -> u64 {
        u64::from(self.tag)
    }

    fn same(self, item: &Tip) -> Option<&Tip> {
        (self.at == item.at).then_some(item)
    }
}

#[derive(Clone, Copy)]
struct Find<'a, S, const N: usize> {
    field: [&'a [u8]; N],
    tag: u32,
    source: S,
}

pub(super) trait Source: Copy {
    type Origin: Copy;
    const RING: bool;

    fn matches<const N: usize>(self, at: NonZero<u32>, field: [&[u8]; N]) -> bool;
    fn start(self, at: NonZero<u32>) -> (Self::Origin, usize);
    fn age(origin: Self::Origin, at: NonZero<u32>) -> usize;
    fn older(self, at: NonZero<u32>, lane: usize) -> Option<NonZero<u32>>;

    fn newest<const N: usize>(
        self,
        plane: Cells<&[Option<Tip>]>,
        field: [&[u8]; N],
        tag: u32,
        first: usize,
        retained: usize,
    ) -> Option<usize> {
        if !Self::RING && first >= retained {
            return None;
        }
        let mut at = plane
            .get(Find {
                field,
                tag,
                source: self,
            })?
            .at;
        let (origin, mut age) = self.start(at);
        while age < first {
            at = self.older(at, N - 1)?;
            let next = Self::age(origin, at);
            if Self::RING && (next <= age || next >= retained) {
                return None;
            }
            age = next;
        }
        (age < retained).then_some(age)
    }
}

fn matches((left, right): (&[u8], &[u8]), field: &[u8]) -> bool {
    match (left, right) {
        (part, []) | ([], part) => part == field,
        _ => {
            field.len() == left.len() + right.len()
                && field.starts_with(left)
                && field.ends_with(right)
        }
    }
}

impl<F: Format<Mode = Direct>> Source for Read<'_, F> {
    type Origin = (Cursor, u32);
    const RING: bool = true;

    fn matches<const N: usize>(self, at: NonZero<u32>, field: [&[u8]; N]) -> bool {
        let entry = Entry { at, read: self };
        let start = entry.row().start;
        let prefix = self.span(start, entry.prefix());
        matches(prefix, field[0])
            && (N == 1
                || matches(
                    self.suffix(start, field[0].len() as u32, entry.bytes()),
                    field[1],
                ))
    }

    fn start(self, at: NonZero<u32>) -> (Self::Origin, usize) {
        let front = Cursor(self.head.live.front.get());
        let period = self.head.shape.period.get();
        let origin = (front, period);
        (origin, Self::age(origin, at))
    }

    fn age((front, period): Self::Origin, at: NonZero<u32>) -> usize {
        front.distance(Cursor(at.get()), period) as usize
    }

    fn older(self, at: NonZero<u32>, lane: usize) -> Option<NonZero<u32>> {
        self.row(at).chain.older(lane)
    }
}

impl<S: Source, const N: usize> Probe<Tip> for Find<'_, S, N> {
    fn hash(self) -> u64 {
        u64::from(self.tag)
    }

    fn same(self, item: &Tip) -> Option<&Tip> {
        (item.tag == self.tag && self.source.matches(item.at, self.field)).then_some(item)
    }
}

impl<S: Source, const N: usize> Key<Tip> for Find<'_, S, N> {
    type Rest = NonZero<u32>;
    fn make(self, at: NonZero<u32>) -> Tip {
        Tip { tag: self.tag, at }
    }
}

impl<S: Source, const N: usize> Find<'_, S, N> {
    fn bind(self, mut half: Cells<&mut [Option<Tip>]>, at: NonZero<u32>) -> u32 {
        match half.entry(self) {
            map::Entry::Occupied(mut tip) => mem::replace(&mut tip.get_mut().at, at).get(),
            map::Entry::Vacant(free) => {
                free.insert(at);
                0
            }
        }
    }
}

impl Chain {
    pub(super) fn bind(
        source: impl Source,
        cells: &mut Halves<'_, Option<Tip>>,
        at: NonZero<u32>,
        field: [&[u8]; 2],
        prefix: Option<u32>,
        exact: u32,
    ) -> Self {
        let [prefixes, exacts] = cells.split();
        let second = Find {
            field,
            tag: exact,
            source,
        }
        .bind(exacts, at);
        let first = match prefix {
            Some(tag) => Find {
                field: [field[0]],
                tag,
                source,
            }
            .bind(prefixes, at),
            None => RETIRED,
        };
        Self {
            tags: [prefix.unwrap_or_default(), exact],
            older: [first, second],
        }
    }

    pub(super) fn retire(&mut self, lane: usize) {
        self.older[lane] |= RETIRED;
    }

    pub(super) fn older(&self, lane: usize) -> Option<NonZero<u32>> {
        NonZero::new(self.older[lane] & !RETIRED)
    }
}
