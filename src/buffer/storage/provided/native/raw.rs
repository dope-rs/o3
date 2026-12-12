use crate::{
    alloc::{self, tail},
    buffer::storage::provided,
    mem::slot,
};
use provided::{sealed, view};
use std::{marker, mem, mem::size_of, num::NonZero, ptr, slice};

/// # Safety
/// `resident()` and each admitted BID's address stay fixed while entered.
/// Each region stays writable through return. The caller passes this context's resident stride.
pub unsafe trait Context {
    fn resident(&self) -> NonZero<u32>;
    fn buffer_ptr(&self, bid: u16, resident: NonZero<u32>) -> *mut u8;
}

struct Ring;

type State = sealed::State<(), Ring>;
type Slot = sealed::Slot<(), ()>;
type Header<C, S = mem::MaybeUninit<State>> = sealed::Header<C, S>;

impl alloc::Blank for Ring {
    const BLANK: Self = Self;
}

impl sealed::Chain<()> for Ring {
    fn link(
        &mut self,
        _: ptr::NonNull<provided::raw::Entry<()>>,
    ) -> mem::MaybeUninit<provided::raw::Data<()>> {
        mem::MaybeUninit::uninit()
    }
}

pub struct Allocation<C> {
    memory: tail::raw::Uninit<Header<C>, Slot, NonZero<u16>>,
}

pub struct Arena<C> {
    entries: tail::raw::Block<Header<C>, mem::MaybeUninit<Slot>, NonZero<u16>>,
}

pub struct Root<'d, C> {
    scope: marker::PhantomData<fn(&'d ()) -> &'d ()>,
    view: tail::raw::View<'d, Header<C, State>, Slot, NonZero<u16>>,
}

pub struct Pending<'d, C> {
    slot: &'d Slot,
    context: marker::PhantomData<fn(&'d C) -> &'d C>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Index {
    pub index: u16,
    pub capacity: NonZero<u16>,
}

impl<C> Arena<C> {
    pub fn try_allocate(count: NonZero<u16>) -> Result<Allocation<C>, alloc::Error> {
        Ok(Allocation {
            memory: tail::Plan::try_new(count)?.try_allocate()?,
        })
    }

    pub fn context(&self) -> &C {
        &tail::raw::View::new(&self.entries).header().context
    }

    /// # Safety
    /// Native completion has ended every projection, account and root borrow.
    /// Reclaim exactly once before reentering or releasing this allocation.
    pub unsafe fn refund_ended(&mut self) {
        for entry in self.entries.as_mut_slice() {
            // SAFETY: enter initialized every entry; the terminal ended all issued access.
            unsafe { entry.assume_init_ref().entry.refund_ended() };
        }
    }
}

impl<C: Context> Arena<C> {
    /// # Safety
    /// This inactive arena and mapping are retained for one generative scope.
    /// End all native and issued access before refund_ended or reentry.
    pub unsafe fn enter(&mut self, accounts: u32) -> Root<'_, C> {
        let resident = self.context().resident();
        Root {
            view: sealed::State::activate(&mut self.entries, resident, accounts),
            scope: marker::PhantomData,
        }
    }
}

impl<C> Allocation<C> {
    pub fn initialize(self, context: C) -> Arena<C> {
        Arena {
            entries: self.memory.init(sealed::Header {
                state: mem::MaybeUninit::uninit(),
                context,
            }),
        }
    }
}

impl<'d, C> Root<'d, C> {
    pub fn context(&self) -> &'d C {
        &self.view.header().context
    }

    pub fn capacity(&self) -> NonZero<u32> {
        self.view.len_proof().extent().into()
    }

    pub fn is_full(&self) -> bool {
        self.view
            .as_slice()
            .iter()
            .all(|slot| slot.entry.is_issued())
    }

    pub fn has_returned(&self) -> bool {
        self.view.header().state.domain.returned.has_items()
    }

    /// # Safety
    /// The native completion uniquely transferred this BID from this same mapping.
    /// Preserve this packet's original BID through every consuming transition.
    pub unsafe fn select(&self, bid: u16) -> Result<Pending<'d, C>, Index> {
        let view = self.view;
        match view.as_slice().get(usize::from(bid)) {
            Some(slot) => Ok(Pending {
                slot,
                context: marker::PhantomData,
            }),
            None => Err(Index {
                index: bid,
                capacity: view.len_proof().extent(),
            }),
        }
    }

    pub fn pop_returned(&self) -> Option<u16> {
        let entry = self.view.header().state.domain.returned.pop()?;
        // SAFETY: this domain returns only entries of its own live tail.
        Some(unsafe { entry.as_ref() }.ordinal)
    }
}

impl<C> Copy for Root<'_, C> {}
impl<C> Clone for Root<'_, C> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<'d, C: Context> Pending<'d, C> {
    pub fn bid(&self) -> u16 {
        self.slot.entry.ordinal
    }

    /// # Safety
    /// The completion initialized its prefix and this packet still owns its unique native token.
    pub unsafe fn publish<'event>(
        self,
        len: usize,
        output: slot::Vacant<'event, provided::Loan<'d, ()>>,
    ) -> Result<slot::Occupied<'event, provided::Loan<'d, ()>>, (Self, view::LengthError)> {
        let slot = self.slot;
        // SAFETY: this pending token retains its live entry. The domain is
        // the first field of the original active header.
        let header = unsafe { slot.entry.domain.cast::<Header<C, State>>().as_ref() };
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
        Ok(output.insert(unsafe { provided::raw::Slice::publish(slot, bytes) }))
    }
}

const _: () = {
    assert!(size_of::<Root<'_, ()>>() == size_of::<usize>());
    assert!(size_of::<Pending<'_, ()>>() == size_of::<usize>());
    assert!(size_of::<Arena<()>>() == size_of::<usize>());
    assert!(size_of::<Slot>() == 3 * size_of::<usize>());
};
