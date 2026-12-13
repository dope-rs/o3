use std::{cell, marker, mem, ops, ptr};

use crate::{
    alloc::{self, tail},
    depot::{
        arena::pool::{
            recycle,
            shared::{Initialized, Resident},
        },
        capacity::Count,
    },
    mem::rc,
};

mod filled;
mod shared;
mod unique;
mod vacant;

pub use filled::Filled;
pub use shared::Shared;
pub use unique::Unique;
pub use vacant::Vacant;

#[repr(C)]
pub(super) struct Root<T, C>(pub(super) recycle::Header<T>, pub(super) C);

type Header<T> = Root<Resident<T>, cell::Cell<usize>>;

#[repr(transparent)]
pub struct Pairs<T>(ptr::NonNull<Header<T>>);

#[repr(transparent)]
pub struct Pair<'a, T>(Unique<'a, Resident<T>>);

#[repr(transparent)]
pub struct Peer<T, const UNIQUE: bool = false>(ptr::NonNull<Counted<T>>);

impl<T> Pairs<T> {
    pub fn try_new(capacity: Count) -> Result<Self, alloc::Error> {
        Ok(Self(
            recycle::Store::try_block(capacity, cell::Cell::new(0))?.into_raw(),
        ))
    }

    pub fn take(&self) -> Option<Pair<'_, T>> {
        let vacant = Vacant::new(&unsafe { self.0.as_ref() }.0)?;
        Some(Pair(unsafe { vacant.reserve_at(self.0.cast().as_ptr()) }))
    }

    unsafe fn owner(entry: ptr::NonNull<Entry<Resident<T>>>) -> ptr::NonNull<Header<T>> {
        let header = unsafe { entry.as_ref().state.get().assume_init() };
        unsafe { ptr::NonNull::new_unchecked(header.cast()) }
    }
}

impl<T> Drop for Pairs<T> {
    fn drop(&mut self) {
        let claims = &unsafe { self.0.as_ref() }.1;
        if let Some(rest) = claims.get().checked_sub(1) {
            claims.set(rest);
        } else {
            type Block<T> = tail::raw::Block<Header<T>, Entry<Resident<T>>, Count>;
            drop(unsafe { Block::from_raw(self.0) });
        }
    }
}

impl<'a, T> Pair<'a, T> {
    pub fn commit(self, value: T) -> (Shared<'a, T>, Peer<T>) {
        let claims = &unsafe { Pairs::owner(self.0.entry).as_ref() }.1;
        claims.set(claims.get() + 1);
        let (observer, peer) = self.0.begin(value).freeze_pair();
        (observer, Peer(unsafe { peer.detach() }.into_raw()))
    }
}

impl<T> Peer<T> {
    pub fn into_unique(self) -> Option<Peer<T, true>> {
        mem::ManuallyDrop::new(self).release().map(Peer)
    }
}

impl<T, const UNIQUE: bool> Peer<T, UNIQUE> {
    fn release(&self) -> Option<ptr::NonNull<Counted<T>>> {
        if UNIQUE || unsafe { crate::mem::raw::Edge::release(self.0.as_ref()) } == rc::Release::Last
        {
            return Some(self.0);
        }
        drop(Pairs(unsafe { Pairs::<T>::owner(self.0.cast()) }));
        None
    }
}

impl<T, const UNIQUE: bool> Drop for Peer<T, UNIQUE> {
    fn drop(&mut self) {
        if let Some(entry) = self.release() {
            let _owner = Pairs(unsafe { Pairs::<T>::owner(entry.cast()) });
            unsafe { crate::mem::raw::Target::destroy(entry) };
        }
    }
}

impl<T, const UNIQUE: bool> ops::Deref for Peer<T, UNIQUE> {
    type Target = T;

    fn deref(&self) -> &T {
        unsafe { self.0.as_ref().entry.value.value.assume_init_ref() }
    }
}

impl<T> ops::DerefMut for Peer<T, true> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { self.0.as_mut().entry.value.value.assume_init_mut() }
    }
}

const _: () = {
    assert!(size_of::<Pairs<()>>() == size_of::<usize>());
    assert!(size_of::<Pair<'_, ()>>() == size_of::<usize>());
    assert!(size_of::<Option<Peer<()>>>() == size_of::<usize>());
};

/// Physical pool slot; its value is the first field for native pointer round trips.
#[derive(Debug)]
#[repr(C)]
pub struct Entry<T> {
    pub(in crate::depot::arena::pool) value: T,
    pub(in crate::depot::arena::pool) state: cell::Cell<mem::MaybeUninit<*mut recycle::Header<T>>>,
}

#[repr(transparent)]
pub struct Detached<T>(ptr::NonNull<Entry<T>>);

impl<T> Detached<T> {
    pub fn as_ptr(&self) -> ptr::NonNull<T> {
        self.0.cast()
    }

    pub(super) unsafe fn from_ptr(value: ptr::NonNull<T>) -> Self {
        Self(value.cast())
    }

    /// # Safety
    /// Keep the original store live through 'a and end all conflicting loans before attachment.
    pub unsafe fn attach<'a>(self) -> Unique<'a, T>
    where
        T: 'a,
    {
        unsafe { Unique::from_entry(mem::ManuallyDrop::new(self).0) }
    }
}

impl<T> Drop for Detached<T> {
    fn drop(&mut self) {
        <() as unique::Policy<T>>::retire(Terminal {
            entry: self.0,
            owner: marker::PhantomData,
        });
    }
}

/// Counted view of the same initialized shared-value slot.
#[derive(Debug)]
#[repr(transparent)]
pub struct Counted<T, B = ()> {
    entry: Entry<Resident<T>>,
    owner: marker::PhantomData<fn(B) -> B>,
}

// SAFETY: this view retains an initialized value and its original pool owner
// until the final counted edge transfers the slot to its retirement policy.
unsafe impl<T, B> crate::mem::raw::Target for Counted<T, B> {
    unsafe fn destroy(pointer: ptr::NonNull<Self>) {
        <Initialized as unique::Policy<Resident<T>>>::retire(Terminal {
            entry: pointer.cast(),
            owner: marker::PhantomData,
        });
    }
}

pub struct Terminal<'a, T> {
    entry: ptr::NonNull<Entry<T>>,
    owner: marker::PhantomData<&'a recycle::Header<T>>,
}

// SAFETY: the transparent view preserves the initialized entry's exact reference domain.
unsafe impl<T, B> crate::mem::raw::Edge for Counted<T, B> {
    fn count(&self) -> &crate::mem::raw::Count {
        crate::mem::raw::Edge::count(&self.entry.value)
    }
}
