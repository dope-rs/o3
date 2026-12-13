use crate::{
    alloc::{self, tail},
    buffer::storage::provided,
    mem::slot,
};
use std::{
    cell,
    mem::{MaybeUninit, align_of, offset_of, size_of},
    ptr,
};

pub(super) mod batch;

pub trait Sealed {}
impl Sealed for () {}
impl Sealed for cell::Cell<u32> {}

#[repr(C)]
pub(super) struct Header<C, S> {
    pub(super) state: S,
    pub(super) context: C,
}

type Link<L> = ptr::NonNull<provided::raw::Entry<L>>;

#[repr(C, align(8))]
pub(super) struct Slot<L: provided::raw::Layout, T> {
    pub(super) entry: provided::raw::Entry<L>,
    pub(super) item: cell::UnsafeCell<MaybeUninit<T>>,
}

impl<L: provided::raw::Layout, T> Slot<L, T> {
    /// # Safety
    /// The caller exclusively owns the initialized item after all projections end.
    pub(super) unsafe fn occupied(&self) -> slot::Occupied<'_, T> {
        // SAFETY: the slot retains this item at its final address for the exclusive loan.
        unsafe { slot::raw::Guard::occupied(self.item.get().cast::<T>()) }
    }
}

pub(super) trait Chain<L: provided::raw::Layout>: alloc::Blank {
    fn link(&self, entry: Link<L>) -> MaybeUninit<provided::raw::Data<L>>;
}

impl Chain<cell::Cell<u32>> for cell::Cell<Option<Link<cell::Cell<u32>>>> {
    fn link(
        &self,
        entry: Link<cell::Cell<u32>>,
    ) -> MaybeUninit<provided::raw::Data<cell::Cell<u32>>> {
        MaybeUninit::new(provided::raw::Data {
            free: self.replace(Some(entry)),
        })
    }
}

#[repr(C)]
pub(super) struct State<L: provided::raw::Layout, F> {
    pub(super) domain: provided::raw::Domain<L>,
    pub(super) free: F,
}

impl<L: provided::raw::Layout, F: Chain<L>> State<L, F> {
    pub(super) fn activate<C, T, M>(
        block: &mut provided::Inactive<C, Self, Slot<L, T>, M::Extent>,
        resident: L::Shared,
        accounts: u32,
    ) -> provided::Active<'_, C, Self, Slot<L, T>, M::Extent>
    where
        M: provided::Mode<T, Layout = L, Free<provided::raw::Entry<L>> = F>,
    {
        const {
            assert!(size_of::<Header<C, MaybeUninit<Self>>>() == size_of::<Header<C, Self>>());
            assert!(align_of::<Header<C, MaybeUninit<Self>>>() == align_of::<Header<C, Self>>());
            assert!(
                offset_of!(Header<C, MaybeUninit<Self>>, context)
                    == offset_of!(Header<C, Self>, context)
            );
            assert!(offset_of!(Header<C, Self>, state) == 0);
            assert!(offset_of!(Self, domain) == 0);
            assert!(offset_of!(Slot<L, T>, entry) == 0);
        }
        let capacity = block.extent();
        let base = tail::raw::View::new(&*block).as_ptr();
        let (header, slots) = block.parts_mut();
        let free = F::BLANK;
        for (index, slot) in slots.iter_mut().enumerate() {
            let slot: &Slot<L, T> = slot.write(Slot {
                entry: provided::raw::Entry::new(base.cast(), M::ordinal(index)),
                item: alloc::Blank::BLANK,
            });
            slot.entry
                .data
                .set(free.link(ptr::NonNull::from(slot).cast()));
        }
        header.state.write(Self {
            domain: provided::raw::Domain::new(resident, accounts, capacity.into()),
            free,
        });
        unsafe { tail::raw::View::from_raw(base) }
    }
}
