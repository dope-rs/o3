use crate::alloc;
use std::{cell::Cell, marker::PhantomData, mem::MaybeUninit, ops, ptr::NonNull, slice, str};

mod block;
mod fill;

pub use block::Block;
pub(crate) use block::Site;
pub use fill::Fill;
pub(in crate::alloc) use fill::Place;

/// Marks a writer whose next position is admitted.
#[derive(Debug)]
pub struct Vacant;

pub struct Filled<B>(PhantomData<B>);

#[repr(C, align(64))]
struct Unit([MaybeUninit<u8>; 64]);

pub trait Plane {
    type Item;
    const COUNT: usize;
}

pub struct Layout<S> {
    bytes: usize,
    prefix: usize,
    units: usize,
    plane: PhantomData<fn(S) -> S>,
}

impl<S: Plane> Layout<S> {
    const ALIGN: usize = align_of::<Unit>();

    fn span() -> Option<usize> {
        let size = S::COUNT.checked_mul(size_of::<S::Item>())?;
        size.checked_add(size_of::<usize>())?
            .checked_next_multiple_of(Self::ALIGN)
    }

    pub fn new(bytes: usize, tail: usize) -> Option<Self> {
        const {
            assert!(align_of::<S::Item>() <= align_of::<usize>());
            assert!(!std::mem::needs_drop::<S::Item>());
        };
        let prefix = bytes.checked_next_multiple_of(Self::ALIGN)?;
        let suffix = tail.checked_next_multiple_of(Self::ALIGN)?;
        let total = prefix.checked_add(Self::span()?)?.checked_add(suffix)?;
        Some(Self {
            bytes,
            prefix,
            units: total / Self::ALIGN,
            plane: PhantomData,
        })
    }

    pub fn try_allocate<T: Plane<Item = S::Item>>(self) -> Result<Reserved<T>, alloc::Error> {
        const { assert!(T::COUNT == S::COUNT) };
        let storage = Block::try_new(self.units, self.bytes)?;
        let head = unsafe { storage.pointer.byte_add(self.prefix).cast::<usize>() };
        unsafe { head.write(0) };
        Ok(Reserved {
            storage,
            head,
            plane: PhantomData,
        })
    }
}

pub struct Reserved<S> {
    storage: Block<MaybeUninit<Unit>, usize, usize>,
    head: NonNull<usize>,
    plane: PhantomData<fn(S) -> S>,
}

impl<S: Plane> Reserved<S> {
    pub fn bind<H: Copy>(self, fields: S) -> Partition<S, H> {
        Partition {
            fields,
            borrow: Cell::new(Access::Vacant),
            allocation: self,
            phase: Cell::new(Phase::published(0, S::COUNT)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access<H> {
    Vacant,
    Borrowed,
    Closing,
    Closed,
    Retired(H),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Partial,
    Ready,
    Busy,
}

impl Phase {
    fn published(count: usize, capacity: usize) -> Self {
        if count == capacity {
            Self::Ready
        } else {
            Self::Partial
        }
    }
}

pub struct Partition<S, H: Copy> {
    phase: Cell<Phase>,
    fields: S,
    borrow: Cell<Access<H>>,
    allocation: Reserved<S>,
}

impl<S, H: Copy> ops::Deref for Partition<S, H> {
    type Target = S;

    fn deref(&self) -> &S {
        &self.fields
    }
}

impl<S, H: Copy> Partition<S, H> {
    pub fn access(&self) -> Access<H> {
        self.borrow.get()
    }

    pub fn try_lend(&self) -> Result<Loan<'_, S, H>, Access<H>> {
        match self.access() {
            Access::Vacant => {
                self.borrow.set(Access::Borrowed);
                Ok(Loan(self))
            }
            state => Err(state),
        }
    }

    pub fn close(&self) {
        self.borrow.set(match self.access() {
            Access::Vacant => Access::Closed,
            Access::Borrowed => Access::Closing,
            state => state,
        });
    }

    pub fn retire(&self, state: H) {
        self.borrow.set(Access::Retired(state));
    }
}

#[repr(transparent)]
pub struct Loan<'a, S, H: Copy>(&'a Partition<S, H>);

impl<'a, S, H: Copy> Loan<'a, S, H> {
    pub const fn source(&self) -> &'a Partition<S, H> {
        self.0
    }

    pub fn region(&mut self) -> Region<'_> {
        Region::new(self)
    }
}

impl<S, H: Copy> Drop for Loan<'_, S, H> {
    fn drop(&mut self) {
        match self.0.access() {
            Access::Borrowed => self.0.borrow.set(Access::Vacant),
            Access::Closing => self.0.borrow.set(Access::Closed),
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Full {
    Items(usize),
    Bytes(usize),
}

pub struct Region<'a>(&'a Block<MaybeUninit<Unit>, usize, usize>);

impl<'a> Region<'a> {
    fn new<S, H: Copy>(loan: &'a mut Loan<'_, S, H>) -> Self {
        Self(&loan.source().allocation.storage)
    }

    pub fn reborrow(&mut self) -> Region<'_> {
        Region(self.0)
    }

    pub fn try_records<T: Copy>(self, items: usize) -> Result<Records<'a, T>, usize> {
        let align = align_of::<Unit>();
        if align_of::<T>() > align {
            return Err(align);
        }
        Ok(Records {
            base: self.0.pointer.cast(),
            back: *self.0.state(),
            len: 0,
            items,
            owner: PhantomData,
        })
    }
}

pub struct Records<'a, T: Copy> {
    base: NonNull<T>,
    back: usize,
    len: usize,
    items: usize,
    owner: PhantomData<Region<'a>>,
}

impl<'a, T: Copy> Records<'a, T> {
    fn available(&self) -> usize {
        self.back - self.len * size_of::<T>()
    }

    pub fn try_copy_str(&mut self, value: &str) -> Result<&'a str, usize> {
        let bytes = self.try_copy(value.as_bytes())?;
        Ok(unsafe { str::from_utf8_unchecked(bytes) })
    }

    pub fn try_copy(&mut self, value: &[u8]) -> Result<&'a [u8], usize> {
        let left = self.available();
        if value.len() > left {
            return Err(left);
        }
        self.back -= value.len();
        let start = self.base.cast::<u8>().as_ptr().wrapping_add(self.back);
        let target =
            unsafe { slice::from_raw_parts_mut(start.cast::<MaybeUninit<u8>>(), value.len()) };
        Ok(target.write_copy_of_slice(value))
    }

    pub fn try_push(&mut self, value: T) -> Result<(), Full> {
        if self.len == self.items {
            return Err(Full::Items(self.items));
        }
        let left = self.available();
        if size_of::<T>() > left {
            return Err(Full::Bytes(left));
        }
        unsafe { self.base.add(self.len).write(value) };
        self.len += 1;
        Ok(())
    }

    pub fn finish(self) -> &'a [T] {
        unsafe { slice::from_raw_parts(self.base.as_ptr(), self.len) }
    }
}

impl<S: Plane, H: Copy> Partition<S, H> {
    pub fn tail_ptr(&self) -> *mut u8 {
        let size = size_of::<usize>() + S::COUNT * size_of::<S::Item>();
        self.allocation
            .head
            .cast::<u8>()
            .as_ptr()
            .wrapping_add(size.next_multiple_of(align_of::<Unit>()))
    }

    pub fn is_empty(&self) -> bool {
        unsafe { self.allocation.head.read() == 0 }
    }

    pub fn try_slots<const READY: bool>(&self) -> Option<Slots<'_, S, READY>> {
        match (self.phase.get(), READY) {
            (Phase::Busy, _) | (Phase::Partial, true) => None,
            _ => {
                self.phase.set(Phase::Busy);
                Some(Slots {
                    owner: &self.allocation,
                    phase: &self.phase,
                })
            }
        }
    }
}

pub struct Slots<'a, S: Plane, const READY: bool = false> {
    phase: &'a Cell<Phase>,
    owner: &'a Reserved<S>,
}

impl<S: Plane, const READY: bool> Drop for Slots<'_, S, READY> {
    fn drop(&mut self) {
        self.phase.set(if READY {
            Phase::Ready
        } else {
            Phase::published(self.count(), S::COUNT)
        });
    }
}

impl<S: Plane, const READY: bool> Slots<'_, S, READY> {
    fn entries(&self) -> NonNull<S::Item> {
        unsafe { self.owner.head.add(1).cast() }
    }

    fn count(&self) -> usize {
        if READY {
            S::COUNT
        } else {
            unsafe { self.owner.head.read() }
        }
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut S::Item> {
        if index >= self.count() {
            return None;
        }
        Some(unsafe { self.entries().add(index).as_mut() })
    }
}

impl<S: Plane> Slots<'_, S> {
    pub fn next_slot(&mut self) -> Option<Position<'_, S::Item>> {
        let index = self.count();
        if index >= S::COUNT {
            return None;
        }
        Some(Position {
            head: self.owner.head,
            index,
            claim: PhantomData,
        })
    }

    pub fn last(&mut self) -> Option<Position<'_, S::Item, true>> {
        let index = self.count().checked_sub(1)?;
        Some(Position {
            head: self.owner.head,
            index,
            claim: PhantomData,
        })
    }

    pub fn drain(&mut self) -> impl DoubleEndedIterator<Item = S::Item> + '_ {
        let n = self.count();
        let base = self.entries();
        unsafe { self.owner.head.write(0) };
        (0..n).map(move |i| unsafe { base.add(i).read() })
    }
}

pub struct Position<'a, T, const INITIALIZED: bool = false> {
    head: NonNull<usize>,
    index: usize,
    claim: PhantomData<&'a mut T>,
}

impl<T, const INITIALIZED: bool> Position<'_, T, INITIALIZED> {
    fn entry(&self) -> NonNull<T> {
        unsafe { self.head.add(1).cast::<T>().add(self.index) }
    }
}

impl<T> Position<'_, T> {
    pub const fn index(&self) -> usize {
        self.index
    }

    pub fn insert(self, value: T) {
        unsafe {
            self.entry().write(value);
            self.head.write(self.index + 1);
        }
    }
}

impl<T> Position<'_, T, true> {
    pub fn pop(self) -> (T, usize) {
        unsafe {
            self.head.write(self.index);
            (self.entry().read(), self.index)
        }
    }
}
