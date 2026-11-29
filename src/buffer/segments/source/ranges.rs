use std::{iter, mem, num::NonZero, ptr};

use crate::{
    alloc::{self, tail},
    buffer::{self, resident},
    mem::{Rejected, raw, rc},
};

#[derive(Debug)]
pub struct Header<'d> {
    count: raw::Count,
    source: resident::Shared<'d>,
}

type View<'a, 'd> = tail::View<'a, Header<'d>, (u32, u32)>;
pub(in crate::buffer) type Allocation<'d> = tail::Uninit<Header<'d>, (u32, u32)>;

#[derive(Debug)]
pub struct Owned<'d> {
    pub(super) owner: raw::Owner<Header<'d>>,
    pub(super) first: u32,
    pub(super) end: u32,
    pub(super) start: u32,
    pub(super) finish: u32,
    pub(super) len: NonZero<usize>,
}

// SAFETY: each edge retains this exact immutable header and initialized tail.
unsafe impl raw::Edge for Header<'_> {
    fn count(&self) -> &raw::Count {
        &self.count
    }
}

// SAFETY: the final edge owns the original header-and-tail allocation.
unsafe impl raw::Target for Header<'_> {
    unsafe fn destroy(pointer: ptr::NonNull<Self>) {
        // SAFETY: Header is the first field of the original tail allocation.
        let view: View<'_, '_> = unsafe { tail::View::from_raw(pointer.cast()) };
        let layout = view.len_proof().layout();
        // SAFETY: all ranges are Copy; only the original source has a destructor.
        unsafe {
            ptr::drop_in_place(pointer.as_ptr());
            alloc::raw::LayoutExt::deallocate(layout, pointer);
        }
    }
}

impl<'d> Header<'d> {
    pub(super) fn try_freeze(
        page: &mut buffer::storage::Owned,
    ) -> Result<raw::Owner<Self>, alloc::Error> {
        let allocation = tail::Plan::<Self, (u32, u32)>::try_new(0)?.try_allocate()?;
        let block = allocation.init(Self {
            count: raw::Count::one(),
            source: resident::Shared::from(mem::take(page).freeze()),
        });
        // SAFETY: the admitted tail has zero entries.
        let mut block = unsafe { block.assume_init() };
        let pointer = ptr::NonNull::from(block.header_mut());
        mem::forget(block);
        // SAFETY: this initialized physical group transfers its sole edge.
        Ok(unsafe { raw::Owner::from_raw(pointer) })
    }

    pub fn source(&self) -> &resident::Shared<'d> {
        &self.source
    }
}

impl<'d> Owned<'d> {
    pub fn source(&self) -> &resident::Shared<'d> {
        self.owner.get().source()
    }

    pub fn into_owner(self) -> raw::Owner<Header<'d>> {
        self.owner
    }

    pub fn split_first(&self) -> (&[u8], Iter<'_, 'd, false>) {
        (
            self.first(),
            Iter {
                source: self,
                next: self.first + 1,
            },
        )
    }

    pub(in crate::buffer) fn allocate(count: NonZero<u32>) -> Result<Allocation<'d>, alloc::Error> {
        Ok(tail::Plan::<Header<'d>, (u32, u32)>::try_new(count.get() as usize)?.try_allocate()?)
    }

    /// # Safety
    /// The nonempty ranges are admitted against this source's unchanged origin.
    /// Their count is `count`, their byte sum is `len`, and count is at least two.
    pub(super) unsafe fn try_new<N: buffer::raw::Length>(
        source: resident::Shared<'d>,
        ranges: &[(N, N)],
        count: NonZero<u32>,
        len: usize,
    ) -> Result<Self, Rejected<resident::Shared<'d>, alloc::Error>> {
        const { assert!(N::MAX <= u32::MAX as usize) };
        let allocation = match Self::allocate(count) {
            Ok(allocation) => allocation,
            Err(error) => return Err(Rejected::new(source, error)),
        };
        // SAFETY: this allocation has the exact admitted range count.
        Ok(unsafe { Self::initialize(allocation, source, ranges, count, len) })
    }

    /// # Safety
    /// The allocation, range count, sum, and source origin were admitted together.
    pub(in crate::buffer) unsafe fn initialize<N: buffer::raw::Length>(
        allocation: Allocation<'d>,
        source: resident::Shared<'d>,
        ranges: &[(N, N)],
        count: NonZero<u32>,
        len: usize,
    ) -> Self {
        // SAFETY: the admitted count is nonzero and exactly matches this range slice.
        let start = unsafe { (*ranges.as_ptr()).0 }.into_usize() as u32;
        let finish =
            unsafe { (*ranges.as_ptr().add(count.get() as usize - 1)).1 }.into_usize() as u32;
        let mut block = allocation.init(Header {
            count: raw::Count::one(),
            source,
        });
        for (slot, &(first, last)) in block.as_mut_slice().iter_mut().zip(ranges) {
            slot.write((first.into_usize() as u32, last.into_usize() as u32));
        }
        // SAFETY: the admitted slice initialized every slot of this exact allocation.
        let mut block = unsafe { block.assume_init() };
        let pointer = ptr::NonNull::from(block.header_mut());
        mem::forget(block);
        Self {
            // SAFETY: the initialized header has exactly one edge, transferred here.
            owner: unsafe { raw::Owner::from_raw(pointer) },
            first: 0,
            end: count.get(),
            start,
            finish,
            len: unsafe { NonZero::new_unchecked(len) },
        }
    }

    pub(super) const fn len(&self) -> usize {
        self.len.get()
    }

    pub(super) const fn count(&self) -> NonZero<u32> {
        // SAFETY: this clipped owner always retains at least one complete range.
        unsafe { NonZero::new_unchecked(self.end - self.first) }
    }

    pub(super) fn resident(&self) -> usize {
        buffer::Residency::resident(&self.owner.get().source)
    }

    fn spans(&self) -> &[(u32, u32)] {
        // SAFETY: this edge retains the original header and its immutable tail.
        let view: View<'_, 'd> = unsafe { tail::View::from_raw(self.owner.as_ptr().cast()) };
        view.as_slice()
    }

    pub(super) unsafe fn span(&self, index: u32) -> (u32, u32) {
        // SAFETY: callers hold first <= index < end within the original tail.
        let (mut start, mut end) = unsafe { *self.spans().get_unchecked(index as usize) };
        if index == self.first {
            start = self.start;
        }
        if index + 1 == self.end {
            end = self.finish;
        }
        (start, end)
    }

    unsafe fn bytes(&self, start: u32, end: u32) -> &[u8] {
        // SAFETY: each clipped range remains within this same immutable source.
        unsafe {
            self.owner
                .get()
                .source
                .as_ref()
                .get_unchecked(start as usize..end as usize)
        }
    }

    pub(super) fn first(&self) -> &[u8] {
        // SAFETY: Owned always retains at least one admitted nonempty range.
        let (start, end) = unsafe { self.span(self.first) };
        unsafe { self.bytes(start, end) }
    }

    /// # Safety
    /// `next` is this exact owner's saved index, with `first <= next <= end`.
    pub(super) unsafe fn next<const RUNS: bool>(&self, next: &mut u32) -> Option<&[u8]> {
        if *next == self.end {
            return None;
        }
        // SAFETY: this index advances once through the retained clipped range sequence.
        let (start, mut end) = unsafe { self.span(*next) };
        *next += 1;
        while RUNS && *next != self.end {
            // SAFETY: the next member remains in the same retained header.
            let (following, finish) = unsafe { self.span(*next) };
            if following != end {
                break;
            }
            end = finish;
            *next += 1;
        }
        Some(unsafe { self.bytes(start, end) })
    }

    pub(super) fn iter<const RUNS: bool>(&self) -> Iter<'_, 'd, RUNS> {
        Iter {
            source: self,
            next: self.first,
        }
    }

    /// # Safety
    /// `index` is the saved position in this exact retained clipped range sequence.
    pub(super) unsafe fn iter_from<const RUNS: bool>(&self, index: u32) -> Iter<'_, 'd, RUNS> {
        Iter {
            source: self,
            next: index,
        }
    }

    pub(super) const fn first_index(&self) -> u32 {
        self.first
    }

    pub(super) fn contiguous(&self) -> Option<&[u8]> {
        let bytes = self.iter::<true>().next()?;
        (bytes.len() == self.len.get()).then_some(bytes)
    }

    /// # Safety
    /// index and these nonempty clipped bytes belong to this unchanged owner.
    pub(super) unsafe fn try_project(
        &self,
        index: u32,
        bytes: std::ops::Range<usize>,
    ) -> Result<Self, rc::Error> {
        Ok(Self {
            owner: self.owner.try_clone()?,
            first: index,
            end: index + 1,
            start: bytes.start as u32,
            finish: bytes.end as u32,
            len: unsafe { NonZero::new_unchecked(bytes.end - bytes.start) },
        })
    }

    pub(super) fn pop_front(&mut self) -> bool {
        let next = self.first + 1;
        if next == self.end {
            return false;
        }
        // SAFETY: the next range remains in this same clipped owner.
        let (start, end) = unsafe { self.span(self.first) };
        let next_start = unsafe { self.span(next) }.0;
        self.len = unsafe { NonZero::new_unchecked(self.len.get() - (end - start) as usize) };
        self.first = next;
        self.start = next_start;
        true
    }
}

#[derive(Clone)]
pub struct Iter<'a, 'd, const RUNS: bool = false> {
    source: &'a Owned<'d>,
    next: u32,
}

impl<const RUNS: bool> Iter<'_, '_, RUNS> {
    pub(super) const fn position(&self) -> u32 {
        self.next
    }
}

impl<'a, const RUNS: bool> Iterator for Iter<'a, '_, RUNS> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        // SAFETY: this iterator retains the same owner and its admitted next index.
        unsafe { self.source.next::<RUNS>(&mut self.next) }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = (self.source.end - self.next) as usize;
        if RUNS && len != 0 {
            (1, Some(len))
        } else {
            (len, Some(len))
        }
    }
}

impl ExactSizeIterator for Iter<'_, '_, false> {}
impl<const RUNS: bool> iter::FusedIterator for Iter<'_, '_, RUNS> {}
