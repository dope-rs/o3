use std::{
    cell, marker,
    mem::{self, MaybeUninit},
    num, ptr, slice,
};

use crate::buffer::storage::{
    provided,
    provided::arena::{
        self, Header, Scope,
        entry::{Counter, Data},
    },
    provided::fixed,
};

/// Borrowed access to the exact active header and slot layout.
#[repr(transparent)]
pub struct Root<'d, T, C = (), L = cell::Cell<u32>> {
    header: &'d Header<C, State<'d>>,
    slots: SlotDomain<'d, T, L>,
}

impl<T, C, L> arena::Arena<T, C, L> {
    /// # Safety
    /// The arena is inactive with every prior scope reclaimed. End all issued access,
    /// then finish the returned scope before releasing its exclusive generation borrow.
    /// For fixed storage, `resident` is initialized to this context's admitted ceiling.
    pub(in crate::buffer::storage::provided) unsafe fn enter<'d>(
        &'d mut self,
        limit: u32,
        resident: mem::MaybeUninit<usize>,
    ) -> (Root<'d, T, C, L>, Scope<'d, T, L>) {
        const {
            assert!(size_of::<Header<C>>() == size_of::<Header<C, State<'_>>>());
            assert!(align_of::<Header<C>>() == align_of::<Header<C, State<'_>>>());
            assert!(
                mem::offset_of!(Header<C>, context)
                    == mem::offset_of!(Header<C, State<'_>>, context)
            );
        }
        let capacity = self.entries.extent();
        let (header, values) = self.entries.parts_mut();
        let header = ptr::from_mut(header).cast::<Header<C, State<'d>>>();
        // SAFETY: both header layouts place the live context at the same offset.
        // The exclusive arena borrow initializes state before lending the header.
        let header = unsafe {
            (&raw mut (*header).state).write(State {
                free: cell::Cell::new(None),
                head: cell::Cell::new(MaybeUninit::uninit()),
                tail: cell::Cell::new(None),
                accounted: Counter::default(),
                capacity,
                limit: limit.min(capacity.get()),
                brand: marker::PhantomData,
            });
            &*header
        };
        let mut free = None;
        for slot in values.iter_mut() {
            let entry = ptr::NonNull::from(slot).cast::<arena::Entry<'d>>();
            // SAFETY: this generation exclusively initializes each complete slot;
            // its item remains in UnsafeCell<MaybeUninit<T>> until insertion.
            unsafe {
                entry
                    .as_ptr()
                    .write(arena::Entry::new(&header.state, resident, free))
            };
            free = Some(entry);
        }
        header.state.free.set(free);
        // SAFETY: every Entry is initialized; the remaining Slot fields are
        // PhantomData and UnsafeCell<MaybeUninit<T>>, which admit uninitialized bytes.
        let slots = unsafe {
            slice::from_raw_parts(
                values.as_ptr().cast::<arena::Slot<'d, T, L>>(),
                values.len(),
            )
        };
        (
            Root {
                header,
                slots: marker::PhantomData,
            },
            Scope {
                slots: slots.iter(),
            },
        )
    }
}

impl<'d, T, C, L> Root<'d, T, C, L> {
    pub const fn context(&self) -> &'d C {
        &self.header.context
    }
    pub fn capacity(&self) -> num::NonZero<u32> {
        self.header.state.capacity
    }
    fn next_free<X: Copy>(&self, context: X) -> Option<provided::Vacant<'d, T, L, X>> {
        let state = &self.header.state;
        let entry = state.free.get()?;
        // SAFETY: the free head is the complete slot from this typed arena.
        let slot = unsafe { entry.cast::<arena::Slot<'d, T, L>>().as_ref() };
        // SAFETY: a free slot contains its original free successor.
        state.free.set(unsafe { slot.entry.data.get().free });
        Some(provided::Vacant { slot, context })
    }
    pub fn pop_returned(&self) -> Option<T> {
        let state = &self.header.state;
        let tail = state.tail.get()?;
        // SAFETY: a live tail guarantees an initialized head from this typed arena.
        let head = unsafe { state.head.get().assume_init() };
        // SAFETY: the list preserves the complete original slot pointer and its type.
        let slot = unsafe { head.cast::<arena::Slot<'d, T, L>>().as_ref() };
        if head == tail {
            state.tail.set(None);
        } else {
            // SAFETY: finish initialized the successor before this slot became a nontail.
            let next = unsafe { slot.entry.data.get().returned };
            state.head.set(MaybeUninit::new(next));
        }
        // SAFETY: the detached slot owns its item after every external and account edge ended.
        let value = unsafe { slot.take_returned() };
        state.push_free(arena::Empty { entry: head });
        Some(value)
    }
    pub fn has_returned(&self) -> bool {
        self.header.state.tail.get().is_some()
    }
}

impl<T, C, L> Clone for Root<'_, T, C, L> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T, C, L> Copy for Root<'_, T, C, L> {}

impl<'d, T, C> Root<'d, T, C> {
    pub fn vacant(&self) -> Option<provided::Vacant<'d, T>> {
        self.next_free(())
    }
}

impl<'d, T, C> Root<'d, T, C, ()> {
    pub fn try_vacant(&self) -> Result<provided::Vacant<'d, T, (), &'d C>, fixed::Full> {
        self.next_free(self.context()).ok_or(fixed::Full {
            capacity: self.capacity(),
        })
    }
}

/// Intrusive roots and accounting owned by one active arena scope.
#[repr(C)]
pub(in crate::buffer::storage::provided) struct State<'d> {
    free: cell::Cell<Option<arena::Link<'d>>>,
    head: cell::Cell<MaybeUninit<arena::Link<'d>>>,
    tail: cell::Cell<Option<arena::Link<'d>>>,
    pub(super) accounted: Counter,
    capacity: num::NonZero<u32>,
    pub(super) limit: u32,
    brand: marker::PhantomData<fn(&'d ()) -> &'d ()>,
}

impl<'d> State<'d> {
    pub(super) fn push_free(&self, node: arena::Empty<'d>) {
        // SAFETY: this affine vacancy retains its exact detached slot.
        unsafe { node.entry.as_ref() }.data.set(Data {
            free: self.free.get(),
        });
        self.free.set(Some(node.entry));
    }
    pub(super) fn finish(&self, node: arena::Ready<'d>) {
        if let Some(last) = self.tail.get() {
            // SAFETY: the old tail is live in this queue and gains its first successor.
            unsafe { last.as_ref() }.data.set(Data {
                returned: node.entry,
            });
        } else {
            self.head.set(MaybeUninit::new(node.entry));
        }
        self.tail.set(Some(node.entry));
    }
}

const _: () = assert!(size_of::<State<'_>>() == 5 * size_of::<usize>());

type SlotDomain<'d, T, L> =
    marker::PhantomData<fn(&'d arena::Slot<'d, T, L>) -> &'d arena::Slot<'d, T, L>>;
