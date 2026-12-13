use crate::{
    alloc,
    base::{marker::ThreadBound, num::bounded},
    buffer::{
        bytes::bounded::{MAX, Value},
        storage::provided::{self, native::timer, sealed, view},
    },
    depot::{self, heap::leased, index},
    mem::Rejected,
};
use std::{cell::Cell, marker, mem, mem::size_of, num::NonZero, ptr, slice, time::Instant};

/// # Safety
/// `resident()` and each admitted BID's address stay fixed while entered.
/// Each region stays writable through return. The caller passes this context's resident stride.
pub unsafe trait Context {
    fn resident(&self) -> NonZero<u32>;
    fn buffer_ptr(&self, bid: u16, resident: NonZero<u32>) -> *mut u8;
}

// SAFETY: the same entered context owns the mapping and receives the original BID and stride.
unsafe impl<C: Context, W: Copy> Context for timer::Clock<C, W> {
    fn resident(&self) -> NonZero<u32> {
        self.state().resident()
    }

    fn buffer_ptr(&self, bid: u16, resident: NonZero<u32>) -> *mut u8 {
        self.state().buffer_ptr(bid, resident)
    }
}

unsafe impl<C: Context, S> Context for (C, S) {
    fn resident(&self) -> NonZero<u32> {
        self.0.resident()
    }

    fn buffer_ptr(&self, bid: u16, resident: NonZero<u32>) -> *mut u8 {
        self.0.buffer_ptr(bid, resident)
    }
}

pub struct Ring;

/// Keep Access private to the installer. Issue Quiescent after this pair's last native loan.
pub trait Dependent {
    type Access;
    type Quiescent;
}

#[must_use]
pub struct Retained<R, C> {
    owner: R,
    backing: C,
    _thread: ThreadBound,
}

type Indexed<C> = provided::raw::Arena<(), C, Ring>;
type Timed<C, S, W> = timer::Clock<(C, S), W>;

impl<R: Dependent, C> Retained<R, C> {
    pub fn new(owner: R, backing: C, _: R::Access) -> Self {
        Self {
            owner,
            backing,
            _thread: ThreadBound::NEW,
        }
    }

    pub fn parts_mut(&mut self, _: R::Access) -> (&mut R, &mut C) {
        (&mut self.owner, &mut self.backing)
    }

    pub fn install<S, W: Copy>(
        self,
        init: provided::raw::Allocation<(), Timed<C, S, W>, Ring>,
        state: S,
        timers: leased::Storage<Instant, Cell<Option<W>>>,
    ) -> Retained<R, Indexed<Timed<C, S, W>>> {
        Retained {
            owner: self.owner,
            backing: init.initialize(timer::Clock::new((self.backing, state), timers)),
            _thread: self._thread,
        }
    }

    pub fn release(self, _: R::Quiescent) -> (R, C) {
        (self.owner, self.backing)
    }

    pub fn try_release<E>(
        self,
        ended: Result<R::Quiescent, E>,
    ) -> Result<(R, C), Rejected<Self, E>> {
        match ended {
            Ok(proof) => Ok(self.release(proof)),
            Err(error) => Err(Rejected::new(self, error)),
        }
    }
}

type Header<C> = sealed::Header<C, sealed::State<(), Ring>>;
type Slot = sealed::Slot<(), ()>;

impl provided::Mode<()> for Ring {
    type Layout = ();
    type Free<E> = Self;
    type Extent = NonZero<u16>;

    fn ordinal(index: usize) -> u16 {
        index as u16
    }
}

impl alloc::Blank for Ring {
    const BLANK: Self = Self;
}

impl sealed::Chain<()> for Ring {
    fn link(
        &self,
        _: ptr::NonNull<provided::raw::Entry<()>>,
    ) -> mem::MaybeUninit<provided::raw::Data<()>> {
        mem::MaybeUninit::uninit()
    }
}

pub struct Pending<'d, C, N = ()> {
    slot: &'d Slot,
    count: N,
    context: marker::PhantomData<fn(&'d C) -> &'d C>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Index {
    pub index: u16,
    pub capacity: NonZero<u16>,
}

const _: () = {
    assert!(size_of::<provided::raw::Root<'_, (), (), Ring>>() == size_of::<usize>());
    assert!(size_of::<Pending<'_, ()>>() == size_of::<usize>());
    assert!(size_of::<Indexed<()>>() == size_of::<usize>());
    assert!(size_of::<Slot>() == 3 * size_of::<usize>());
};

impl<C: Context> Indexed<C> {
    /// # Safety
    /// This inactive arena and mapping are retained for one generative scope.
    /// End all native and issued access before refund_ended or reentry.
    pub unsafe fn enter(&mut self, accounts: u32) -> provided::raw::Root<'_, (), C, Ring> {
        let resident = self.context().resident();
        self.prepare(accounts, resident)
    }

    /// # Safety
    /// Native completion ended every projection, account and root borrow from enter.
    /// Reclaim once before reentry or release, with the original paying budgets live.
    pub unsafe fn refund_ended(&mut self) {
        for slot in self.entries.as_mut_slice() {
            // SAFETY: enter initialized every entry; the terminal ended all issued access.
            unsafe { slot.assume_init_ref().entry.refund_live() };
        }
    }
}

impl<'d, C> provided::raw::Root<'d, (), C, Ring> {
    pub fn is_full(&self) -> bool {
        self.view
            .as_slice()
            .iter()
            .all(|slot| slot.entry.is_issued())
    }

    /// # Safety
    /// The native completion uniquely transferred this BID from this same mapping.
    /// Its first min(count, resident) bytes are initialized and that length fits i32.
    pub unsafe fn select(&self, bid: u16, count: u32) -> Result<Pending<'d, C, u32>, Index> {
        let view = self.view;
        match view.as_slice().get(usize::from(bid)) {
            Some(slot) => Ok(Pending {
                slot,
                count,
                context: marker::PhantomData,
            }),
            None => Err(Index {
                index: bid,
                capacity: view.len_proof().extent(),
            }),
        }
    }

    pub fn pop_returned(&self) -> Option<Pending<'d, C>> {
        let head = self.view.header().state.domain.returned.pop()?;
        let slot = unsafe { head.cast::<Slot>().as_ref() };
        Some(Pending {
            slot,
            count: (),
            context: marker::PhantomData,
        })
    }
}

impl<C: Context, N> Pending<'_, C, N> {
    pub fn bid(&self) -> u16 {
        self.slot.entry.ordinal
    }
}

impl<'d, C: Context> Pending<'d, C, u32> {
    pub fn publish(self) -> Result<Value<provided::Loan<'d, ()>>, (Self, view::LengthError)> {
        let len = self.count as usize;
        let slot = self.slot;
        // SAFETY: this pending token retains its live entry. The domain is
        // the first field of the original active header.
        let header = unsafe { slot.entry.domain.cast::<Header<C>>().as_ref() };
        let resident = header.state.domain.resident;
        if len > resident.get() as usize {
            return Err((self, view::LengthError::new(len, resident.get())));
        }
        // SAFETY: this pending BID owns the initialized prefix in the same live
        // mapping, and len is bounded by that mapping's resident capacity.
        let bytes = unsafe {
            slice::from_raw_parts_mut(header.context.buffer_ptr(slot.entry.ordinal, resident), len)
        };
        // SAFETY: this affine pending token owns the native slot and its admitted disjoint bytes.
        Ok(Value(unsafe { provided::raw::Slice::publish(slot, bytes) }))
    }
}

type Width = bounded::raw::NonZeroU32<1, { MAX as u32 }>;

pub struct Pool {
    bytes: Vec<u8>,
    free: Vec<u16>,
    width: Width,
    _thread: ThreadBound,
}

pub struct Address {
    base: *mut u8,
    width: Width,
}

pub struct Claim<'a> {
    pool: &'a mut Pool,
    bid: u16,
}

impl Pool {
    pub fn try_new(entries: NonZero<u16>, width: Width) -> Result<(Self, Address), alloc::Error> {
        let count = usize::from(entries.get());
        let len = count
            .checked_mul(width.get() as usize)
            .ok_or(alloc::Overflow)?;
        let mut bytes = alloc::Global.try_vec(len)?;
        bytes.resize(len, 0);
        let mut free = alloc::Global.try_vec(count)?;
        free.extend((0..entries.get()).rev());
        let address = Address {
            base: bytes.as_mut_ptr(),
            width,
        };
        Ok((
            Self {
                bytes,
                free,
                width,
                _thread: ThreadBound::NEW,
            },
            address,
        ))
    }

    pub fn capacity(&self) -> NonZero<u32> {
        self.width.nonzero()
    }

    pub fn has_free(&self) -> bool {
        !self.free.is_empty()
    }

    pub fn take(&mut self) -> Option<Claim<'_>> {
        let bid = *self.free.last()?;
        Some(Claim { pool: self, bid })
    }

    pub fn recycle(vacant: depot::raw::Proof<(&mut Self, u16), index::Vacant<Self>>) {
        let (pool, bid) = vacant.into_inner();
        pool.free.push(bid);
    }
}

impl Claim<'_> {
    pub fn output(&mut self) -> Value<&mut [u8]> {
        let width = self.pool.width.get() as usize;
        let base = self.pool.bytes.as_mut_ptr();
        let offset = usize::from(self.bid) * width;
        Value(unsafe { slice::from_raw_parts_mut(base.add(offset), width) })
    }

    pub fn issue(self) -> u16 {
        let free = &mut self.pool.free;
        unsafe { free.set_len(free.len() - 1) };
        self.bid
    }
}

unsafe impl Context for Address {
    fn resident(&self) -> NonZero<u32> {
        self.width.nonzero()
    }

    fn buffer_ptr(&self, bid: u16, resident: NonZero<u32>) -> *mut u8 {
        address(self.base, bid, resident)
    }
}

pub trait Geometry: Copy {
    fn entries(self) -> NonZero<u16>;
    fn width(self) -> Width;
}

type Region<L> = (ptr::NonNull<u8>, NonZero<usize>, L);

#[derive(Debug)]
pub struct Mapped<L> {
    base: ptr::NonNull<u8>,
    bytes: NonZero<usize>,
    geometry: L,
    _thread: ThreadBound,
}

#[derive(Debug)]
pub struct Offered<L>(Mapped<L>);

pub struct Selected<'a, L> {
    mapping: &'a Mapped<L>,
    index: u16,
}

impl<L> Offered<L> {
    pub fn new(ready: depot::raw::Proof<Region<L>, index::Initialized<Self>>) -> Self {
        let (base, bytes, geometry) = ready.into_inner();
        Self(Mapped {
            base,
            bytes,
            geometry,
            _thread: ThreadBound::NEW,
        })
    }

    pub fn mapping(&self) -> &Mapped<L> {
        &self.0
    }

    pub fn into_mapped(self) -> Mapped<L> {
        self.0
    }

    pub fn select(&mut self, index: u16) -> Option<Selected<'_, L>>
    where
        L: Geometry,
    {
        if index >= self.0.geometry.entries().get() {
            return None;
        }
        Some(Selected {
            mapping: &self.0,
            index,
        })
    }
}

impl<L> Mapped<L> {
    pub fn geometry(&self) -> &L {
        &self.geometry
    }

    pub fn as_ptr(&self) -> *const u8 {
        self.base.as_ptr()
    }

    pub fn into_parts(self) -> (ptr::NonNull<u8>, NonZero<usize>) {
        (self.base, self.bytes)
    }
}

unsafe impl<L: Geometry> Context for Mapped<L> {
    fn resident(&self) -> NonZero<u32> {
        self.geometry.width().nonzero()
    }

    fn buffer_ptr(&self, index: u16, resident: NonZero<u32>) -> *mut u8 {
        address(self.base.as_ptr(), index, resident)
    }
}

impl<L: Geometry> Selected<'_, L> {
    pub fn bytes(&self, len: u32) -> Option<&[u8]> {
        let stride = self.mapping.resident();
        if len > stride.get() {
            return None;
        }
        let start = self.mapping.buffer_ptr(self.index, stride);
        Some(unsafe { slice::from_raw_parts(start, len as usize) })
    }

    pub fn into_index(self) -> u16 {
        self.index
    }
}

fn address(base: *mut u8, index: u16, resident: NonZero<u32>) -> *mut u8 {
    base.wrapping_add(usize::from(index).wrapping_mul(resident.get() as usize))
}
