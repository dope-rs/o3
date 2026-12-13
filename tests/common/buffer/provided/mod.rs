use std::{
    cell::{Cell, UnsafeCell},
    collections,
    num::NonZero,
    pin::Pin,
};

use o3::{
    alloc,
    base::num::bounded,
    buffer::{
        self,
        bytes::bounded::{MAX, Value},
        resident,
        storage::provided,
    },
};
use provided::{account, native, view};

use crate::common::Counted;

pub mod scope;
use scope::Scoped as _;

#[derive(Debug)]
pub struct Item<'a> {
    _drops: Counted<&'a Cell<Option<usize>>>,
    pub bytes: Vec<u8>,
}

impl<'a> Item<'a> {
    pub fn try_bound<T: buffer::raw::Source>(
        source: T,
    ) -> Result<Value<T>, bounded::Overflow<{ MAX as u32 }>> {
        Value::try_new(source).map_err(|rejected| rejected.into_parts().1)
    }

    pub fn try_new(
        bytes: &[u8],
        drops: &'a Cell<Option<usize>>,
    ) -> Result<Self, collections::TryReserveError> {
        let mut owned = Vec::new();
        owned.try_reserve_exact(bytes.len())?;
        owned.extend_from_slice(bytes);
        Ok(Self {
            _drops: Counted(drops),
            bytes: owned,
        })
    }

    pub fn try_scope(
        f: impl for<'d> FnOnce(
            provided::raw::Slice<&'d mut [u8], provided::raw::Owner<'d, provided::raw::Paid<()>>>,
            resident::Budget<'d, ()>,
            &provided::raw::Root<'d, [u8; 7]>,
        ),
    ) -> Result<(), Error> {
        let mut arena = provided::raw::Arena::<[u8; 7]>::try_allocate(NonZero::<u32>::MIN)
            .map_err(Error::Allocation)?
            .initialize(());
        let mut domain = resident::Domain::new();
        arena.scope(Pin::new(&mut domain), |seed, arena, domain| {
            let budget = domain
                .get_mut()
                .try_budget(7, seed)
                .map_err(Error::Budget)?;
            let slot = arena.vacant().ok_or(Error::SlotEmpty)?;
            let unique = slot
                .try_insert(*b"exactly", 7)
                .map_err(|rejected| Error::Projection(rejected.discard()))?;
            f(unique.bill(), budget, &arena);
            Ok(())
        })
    }
}

impl AsMut<[u8]> for Item<'_> {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
}

#[derive(Debug)]
pub enum Error {
    Allocation(alloc::Error),
    Budget(resident::Reuse),
    Buffer(collections::TryReserveError),
    SlotEmpty,
    Projection(view::LengthError),
    NativeIndex(native::raw::Index),
    Account(account::Cause),
}

pub struct Native(pub [UnsafeCell<[u8; 4]>; 2]);

#[derive(Clone, Copy)]
pub struct Layout;

impl native::raw::Geometry for Layout {
    fn entries(self) -> NonZero<u16> {
        NonZero::<u16>::MIN.saturating_add(1)
    }

    fn width(self) -> bounded::raw::NonZeroU32<1, { MAX as u32 }> {
        bounded::raw::NonZeroU32::exact::<4>()
    }
}

// SAFETY: each BID selects its own fixed cell with exclusive native custody.
unsafe impl native::raw::Context for Native {
    fn resident(&self) -> NonZero<u32> {
        NonZero::<u32>::MIN.saturating_add(3)
    }

    fn buffer_ptr(&self, bid: u16, _: NonZero<u32>) -> *mut u8 {
        UnsafeCell::raw_get(self.0.as_ptr().wrapping_add(usize::from(bid))).cast()
    }
}

#[derive(Debug)]
pub struct Fixed {
    pub len: usize,
    pub resident: NonZero<u32>,
}

impl buffer::raw::Fixed<Item<'_>> for Fixed {
    fn resident(&self) -> NonZero<u32> {
        self.resident
    }

    unsafe fn project<'a, 'id>(
        &'a self,
        item: &'a mut Item<'_>,
        limit: buffer::raw::Limit<'id>,
    ) -> buffer::raw::Projection<'a, 'id> {
        // SAFETY: the context admits this initialized prefix and fixed ceiling.
        unsafe { limit.project(item.as_mut().get_unchecked_mut(..self.len)) }
    }
}
