use std::{
    alloc::Layout,
    mem::{self, MaybeUninit},
    ptr,
};

use crate::{
    alloc,
    depot::map::{
        Plan,
        keyed::{Cells, Halves, PlaneError, PlanePlan, Planes},
    },
    depot::{self, index::Initialized},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Full {
    Entries { len: usize, limit: usize },
    Length { first: usize, second: usize },
    Bytes { required: usize, limit: usize },
}

#[derive(Clone, Copy)]
struct Record<R> {
    payload: R,
    start: u32,
    split: u32,
    end: u32,
}

#[derive(Clone, Copy, Default)]
struct Used {
    rows: u32,
    bytes: u32,
}

struct Header<H> {
    value: H,
    used: Used,
}

type Slot<R> = MaybeUninit<Record<R>>;
type Byte = MaybeUninit<u8>;

pub struct JournalPlan<H, R, T> {
    plan: PlanePlan<Header<H>, Slot<R>, Option<T>, Byte>,
}

pub struct Journal<H, R, T> {
    planes: Planes<Header<H>, Slot<R>, Option<T>, Byte>,
}

pub struct Append<'a, R, T> {
    used: &'a mut Used,
    rows: &'a mut [Slot<R>],
    cells: Halves<'a, Option<T>>,
    data: &'a mut [Byte],
    input: [&'a [u8]; 2],
    end: u32,
}

#[derive(Clone, Copy)]
pub struct Lines<'a, R> {
    records: &'a [Record<R>],
    data: &'a [u8],
}

#[derive(Clone, Copy)]
pub struct Line<'a, R> {
    record: &'a Record<R>,
    data: &'a [u8],
}

impl<H, R: Copy, T: Copy> JournalPlan<H, R, T> {
    pub const WIDTH: usize = size_of::<Record<R>>();

    pub fn try_new(plan: Plan, bytes: u32) -> Result<Self, PlaneError> {
        Ok(Self {
            plan: PlanePlan::try_new(plan, bytes, usize::MAX)?,
        })
    }

    pub fn layout(&self) -> Layout {
        self.plan.layout()
    }

    pub fn try_allocate(&self, value: H) -> Result<Journal<H, R, T>, alloc::Exhausted> {
        Ok(Journal {
            planes: self.plan.try_allocate(Header {
                value,
                used: Used::default(),
            })?,
        })
    }
}

impl Used {
    fn lines<'a, R>(self, rows: &'a [Slot<R>], data: &'a [Byte]) -> Lines<'a, R> {
        unsafe {
            Lines {
                records: rows.get_unchecked(..self.rows as usize).assume_init_ref(),
                data: data.get_unchecked(..self.bytes as usize).assume_init_ref(),
            }
        }
    }
}

impl<H, R: Copy, T: Copy> Journal<H, R, T> {
    pub fn header(&self) -> &H {
        &self.planes.view().header().value
    }

    pub fn header_mut(&mut self) -> &mut H {
        &mut self.planes.header_mut().value
    }

    pub fn len(&self) -> usize {
        self.planes.view().header().used.rows as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn limits(&self) -> (usize, usize) {
        let (rows, data) = self.planes.view().parts();
        (rows.len(), data.len())
    }

    pub fn lines(&self) -> Lines<'_, R> {
        let view = self.planes.view();
        let (rows, data) = view.parts();
        view.header().used.lines(rows, data)
    }

    pub fn cell<const N: usize>(&self) -> Cells<&[Option<T>]> {
        self.planes.view().cell::<N>()
    }

    pub fn drain(&mut self) -> (impl Iterator<Item = &R>, Halves<'_, Option<T>>) {
        let (head, rows, cells, data) = self.planes.parts_mut();
        let live = mem::take(&mut head.used).lines(rows, data);
        (live.records.iter().map(|row| &row.payload), cells)
    }

    pub fn try_append<'a>(&'a mut self, input: [&'a [u8]; 2]) -> Result<Append<'a, R, T>, Full> {
        let (head, rows, cells, data) = self.planes.parts_mut();
        let len = head.used.rows as usize;
        if len == rows.len() {
            return Err(Full::Entries {
                len,
                limit: rows.len(),
            });
        }
        let [first, second] = input.map(<[u8]>::len);
        let required = (head.used.bytes as usize)
            .checked_add(first + second)
            .ok_or(Full::Length { first, second })?;
        if required > data.len() {
            return Err(Full::Bytes {
                required,
                limit: data.len(),
            });
        }
        Ok(Append {
            used: &mut head.used,
            rows,
            cells,
            data,
            input,
            end: required as u32,
        })
    }
}

impl<'a, R: Copy, T> Append<'a, R, T> {
    pub(in crate::depot::map) fn input(&self) -> [&'a [u8]; 2] {
        self.input
    }

    pub fn ordinal(&self) -> u32 {
        self.used.rows
    }

    pub fn parts_mut(&mut self) -> (Lines<'_, R>, &mut Halves<'a, Option<T>>) {
        (self.used.lines(self.rows, self.data), &mut self.cells)
    }

    pub(in crate::depot::map) fn issued(
        slot: depot::raw::Proof<(&mut Self, usize), Initialized<R>>,
    ) -> &mut R {
        let (owner, index) = slot.into_inner();
        unsafe {
            &mut owner
                .rows
                .get_unchecked_mut(index)
                .assume_init_mut()
                .payload
        }
    }

    pub fn commit(self, payload: R) {
        let [first, second] = self.input;
        let start = self.used.bytes;
        let split = start + first.len() as u32;
        let row = self.used.rows;
        unsafe {
            self.rows.get_unchecked_mut(row as usize).write(Record {
                payload,
                start,
                split,
                end: self.end,
            });
            let base = self.data.as_mut_ptr().cast::<u8>();
            ptr::copy_nonoverlapping(first.as_ptr(), base.add(start as usize), first.len());
            ptr::copy_nonoverlapping(second.as_ptr(), base.add(split as usize), second.len());
        }
        *self.used = Used {
            rows: row + 1,
            bytes: self.end,
        };
    }
}

impl<'a, R> Lines<'a, R> {
    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub(in crate::depot::map) fn issued(
        slot: depot::raw::Proof<(Self, usize), Initialized<R>>,
    ) -> Line<'a, R> {
        let (owner, index) = slot.into_inner();
        Line {
            record: unsafe { owner.records.get_unchecked(index) },
            data: owner.data,
        }
    }

    pub fn iter(
        &self,
    ) -> impl DoubleEndedIterator<Item = Line<'a, R>> + ExactSizeIterator + use<'a, R> {
        let data = self.data;
        self.records.iter().map(move |record| Line { record, data })
    }
}

impl<'a, R> Line<'a, R> {
    pub fn payload(&self) -> &'a R {
        &self.record.payload
    }

    pub fn bytes(&self) -> u32 {
        self.record.end - self.record.start
    }

    pub fn slices<const N: usize>(&self) -> [&'a [u8]; N] {
        const { assert!(N == 1 || N == 2) }
        let split = self.record.split as usize;
        unsafe {
            let mut parts = [self.data.get_unchecked(self.record.start as usize..split); N];
            if let Some(second) = parts.get_mut(1) {
                *second = self.data.get_unchecked(split..self.record.end as usize);
            }
            parts
        }
    }
}
