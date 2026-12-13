use std::{alloc::Layout, mem::MaybeUninit, ptr};

use crate::{
    alloc::{self, tail},
    depot::map::{Plan, keyed::Cells},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaneError {
    Records {
        entries: usize,
        width: usize,
    },
    IndexEnd {
        start: usize,
        len: usize,
    },
    DataEnd {
        start: usize,
        len: usize,
    },
    Resident {
        bytes: usize,
        cause: alloc::Overflow,
    },
}

#[derive(Clone, Copy)]
struct Extent {
    rows: u32,
    cells: u32,
}

struct Header<H, R, C, B> {
    value: H,
    extent: Extent,
    _align: [(R, C, B); 0],
}

struct Segments<R, C, B> {
    records: *mut [R],
    index: *mut [[C; 2]],
    data: *mut [B],
}

pub struct PlanePlan<H, R, C, B = u8> {
    allocation: tail::Plan<Header<H, R, C, B>, u8>,
    extent: Extent,
}

pub struct Planes<H, R, C, B = u8> {
    block: tail::raw::Block<Header<H, R, C, B>, MaybeUninit<u8>>,
}

pub struct PlaneView<'a, H, R, C, B = u8> {
    block: tail::raw::View<'a, Header<H, R, C, B>, MaybeUninit<u8>>,
}

pub struct Halves<'a, C> {
    index: &'a mut [[C; 2]],
}

impl Extent {
    fn segments<R, C, B>(self, base: *mut MaybeUninit<u8>, len: usize) -> Segments<R, C, B> {
        let rows = self.rows as usize;
        let cells = self.cells as usize;
        let offset = rows * size_of::<R>();
        let data = offset + cells * size_of::<[C; 2]>();
        Segments {
            records: ptr::slice_from_raw_parts_mut(base.cast(), rows),
            index: ptr::slice_from_raw_parts_mut(base.wrapping_add(offset).cast(), cells),
            data: ptr::slice_from_raw_parts_mut(base.wrapping_add(data).cast(), len - data),
        }
    }
}

impl<H, R, C, B> Copy for PlanePlan<H, R, C, B> {}

impl<H, R, C, B> Clone for PlanePlan<H, R, C, B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<H, R, C, B> PlanePlan<H, R, C, B> {
    pub fn try_new(plan: Plan, bytes: u32, maximum: usize) -> Result<Self, PlaneError> {
        const {
            assert!(size_of::<R>() != 0);
            assert!(size_of::<R>().is_multiple_of(align_of::<C>()));
            assert!(size_of::<B>() == 1);
        }
        let entries = plan.capacity().get();
        let width = size_of::<R>();
        let start = entries
            .checked_mul(width)
            .filter(|size| *size <= maximum)
            .ok_or(PlaneError::Records { entries, width })?;
        let cells = plan.cells().max(2);
        let len = cells.saturating_mul(size_of::<[C; 2]>());
        let start = start
            .checked_add(len)
            .filter(|size| *size <= maximum)
            .ok_or(PlaneError::IndexEnd { start, len })?;
        let len = bytes as usize;
        let bytes = start
            .checked_add(len)
            .filter(|size| *size <= maximum)
            .ok_or(PlaneError::DataEnd { start, len })?;
        Ok(Self {
            allocation: tail::Plan::try_new(bytes)
                .map_err(|cause| PlaneError::Resident { bytes, cause })?,
            extent: Extent {
                rows: plan.capacity().raw(),
                cells: cells as u32,
            },
        })
    }

    pub const fn index_bytes(self) -> usize {
        self.extent.cells as usize * size_of::<[C; 2]>()
    }

    pub const fn tail_bytes(self) -> usize {
        self.allocation.extent()
    }

    pub const fn size(self) -> usize {
        self.allocation.size()
    }

    pub fn layout(self) -> Layout {
        self.allocation.layout()
    }

    pub fn try_allocate(self, header: H) -> Result<Planes<H, R, C, B>, alloc::Exhausted>
    where
        R: Copy + alloc::Blank,
        C: Copy + alloc::Blank,
        B: Copy + alloc::Blank,
    {
        let mut block = self.allocation.try_allocate()?.init(Header {
            value: header,
            extent: self.extent,
            _align: [],
        });
        let tail = block.as_mut_slice();
        let planes = self
            .extent
            .segments::<MaybeUninit<R>, MaybeUninit<C>, MaybeUninit<B>>(
                tail.as_mut_ptr(),
                tail.len(),
            );
        unsafe {
            (&mut *planes.records).fill(MaybeUninit::new(R::BLANK));
            (&mut *planes.index).fill([MaybeUninit::new(C::BLANK); 2]);
            (&mut *planes.data).fill(MaybeUninit::new(B::BLANK));
        }
        Ok(Planes { block })
    }
}

impl<H, R, C, B> Planes<H, R, C, B> {
    pub fn header_mut(&mut self) -> &mut H {
        &mut self.block.header_mut().value
    }

    pub fn view(&self) -> PlaneView<'_, H, R, C, B> {
        PlaneView {
            block: tail::raw::View::new(&self.block),
        }
    }

    pub fn parts_mut(&mut self) -> (&mut H, &mut [R], Halves<'_, C>, &mut [B]) {
        let (head, tail) = self.block.parts_mut();
        let planes = head.extent.segments(tail.as_mut_ptr(), tail.len());
        unsafe {
            (
                &mut head.value,
                &mut *planes.records,
                Halves {
                    index: &mut *planes.index,
                },
                &mut *planes.data,
            )
        }
    }
}

impl<H, R, C, B> Copy for PlaneView<'_, H, R, C, B> {}

impl<H, R, C, B> Clone for PlaneView<'_, H, R, C, B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<'a, H, R, C, B> PlaneView<'a, H, R, C, B> {
    fn segments(self) -> Segments<R, C, B> {
        let tail = self.block.as_slice();
        self.block
            .header()
            .extent
            .segments(tail.as_ptr().cast_mut(), tail.len())
    }

    pub fn header(self) -> &'a H {
        &self.block.header().value
    }

    pub fn parts(self) -> (&'a [R], &'a [B]) {
        let planes = self.segments();
        unsafe { (&*planes.records, &*planes.data) }
    }
}

impl<'a, H, R, T, B> PlaneView<'a, H, R, Option<T>, B> {
    pub fn cell<const N: usize>(self) -> Cells<&'a [Option<T>]> {
        const { assert!(N == 1 || N == 2) }
        let index = unsafe { &*self.segments().index };
        let (left, right) = index.as_flattened().split_at(index.len());
        Cells {
            rows: if N == 1 { left } else { right },
        }
    }
}

impl<T> Halves<'_, Option<T>> {
    pub fn split(&mut self) -> [Cells<&mut [Option<T>]>; 2] {
        let count = self.index.len();
        let (left, right) = self.index.as_flattened_mut().split_at_mut(count);
        [Cells { rows: left }, Cells { rows: right }]
    }
}

const _: () = {
    assert!(size_of::<Planes<(), u32, Option<u32>>>() == size_of::<usize>());
    assert!(size_of::<PlaneView<'_, (), u32, Option<u32>>>() == size_of::<usize>());
};
