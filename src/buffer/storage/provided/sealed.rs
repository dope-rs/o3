use crate::{
    alloc::{self, tail},
    buffer::storage::provided,
    mem::slot,
};
use std::{
    cell,
    mem::{MaybeUninit, align_of, offset_of, size_of},
    num::NonZero,
    ptr,
};

pub trait Sealed {}
impl Sealed for () {}
impl Sealed for cell::Cell<u32> {}

#[repr(C)]
pub(in crate::buffer::storage::provided) struct Header<C, S> {
    pub(in crate::buffer::storage::provided) state: S,
    pub(in crate::buffer::storage::provided) context: C,
}

type Link<L> = ptr::NonNull<provided::raw::Entry<L>>;
type Inactive<C, S, T, N> = tail::raw::Block<Header<C, MaybeUninit<S>>, MaybeUninit<T>, N>;

#[repr(C, align(8))]
pub(in crate::buffer::storage::provided) struct Slot<L: provided::raw::Layout, I> {
    pub(in crate::buffer::storage::provided) entry: provided::raw::Entry<L>,
    pub(in crate::buffer::storage::provided) item: I,
}

impl<L: provided::raw::Layout, T> Slot<L, cell::UnsafeCell<MaybeUninit<T>>> {
    /// # Safety
    /// The caller exclusively owns the initialized item after all projections end.
    pub(in crate::buffer::storage::provided) unsafe fn occupied(&self) -> slot::Occupied<'_, T> {
        // SAFETY: the slot retains this item at its final address for the exclusive loan.
        unsafe { slot::raw::Adopt::occupied(self.item.get().cast::<T>()) }
    }
}

pub(in crate::buffer::storage::provided) trait Chain<L: provided::raw::Layout>:
    alloc::Blank
{
    fn link(&mut self, entry: Link<L>) -> MaybeUninit<provided::raw::Data<L>>;
}

#[repr(C)]
pub(in crate::buffer::storage::provided) struct State<L: provided::raw::Layout, F> {
    pub(in crate::buffer::storage::provided) domain: provided::raw::Domain<L>,
    pub(in crate::buffer::storage::provided) free: F,
}

impl<L: provided::raw::Layout, F: Chain<L>> State<L, F> {
    pub(in crate::buffer::storage::provided) fn activate<C, I, N>(
        block: &mut Inactive<C, Self, Slot<L, I>, N>,
        resident: L::Shared,
        accounts: u32,
    ) -> tail::raw::View<'_, Header<C, Self>, Slot<L, I>, N>
    where
        I: alloc::Blank,
        N: alloc::raw::TailExtent + Into<NonZero<u32>>,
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
            assert!(offset_of!(Slot<L, I>, entry) == 0);
        }
        let capacity = block.extent();
        let base = tail::raw::View::new(&*block).as_ptr();
        let (header, slots) = block.parts_mut();
        let mut free = F::BLANK;
        for (slot, ordinal) in slots.iter_mut().zip(L::ordinals()) {
            let slot: &Slot<L, I> = slot.write(Slot {
                entry: provided::raw::Entry::new(base.cast(), ordinal),
                item: I::BLANK,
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
