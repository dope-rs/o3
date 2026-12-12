use std::{cell, marker, mem, ops, pin, ptr};

use crate::{
    depot::arena::pool::{
        self, recycle,
        shared::{Initialized, Resident},
    },
    mem::rc,
};

pub(in crate::depot::arena::pool) use policy::Policy;

mod policy;

pub struct Vacant<'a, T> {
    entry: ptr::NonNull<Entry<T>>,
    owner: &'a recycle::Header<T>,
}

#[repr(transparent)]
pub struct Unique<'a, T, P: Policy<T> = ()> {
    entry: ptr::NonNull<Entry<T>>,
    owner: pool::Domain<'a, T, P>,
}

#[derive(Debug)]
#[repr(transparent)]
pub struct Shared<'a, T> {
    entry: crate::mem::raw::Owner<Counted<T>>,
    owner: marker::PhantomData<fn(&'a T) -> &'a T>,
}

impl<'a, T> Vacant<'a, T> {
    pub(crate) fn new(owner: &'a recycle::Header<T>) -> Option<Self> {
        if let Some(slot) = Self::recycled(owner) {
            return Some(slot);
        }
        let end = owner.unissued_end.get();
        // SAFETY: a distinct end bounds a nonempty prefix of this allocation.
        (end != owner.first).then(|| unsafe { Self::unissued(owner, end) })
    }

    fn recycled(owner: &'a recycle::Header<T>) -> Option<Self> {
        let entry = ptr::NonNull::new(owner.free.get())?;
        // SAFETY: recycle stores the old free head in this entry before it can be taken.
        owner
            .free
            .set(unsafe { entry.as_ref().state.get().assume_init() }.cast());
        Some(Self { entry, owner })
    }

    unsafe fn unissued(owner: &'a recycle::Header<T>, end: *mut Entry<T>) -> Self {
        // SAFETY: end bounds the nonempty unissued prefix of this live pool.
        let entry = unsafe { ptr::NonNull::new_unchecked(end.sub(1)) };
        owner.unissued_end.set(entry.as_ptr());
        Self { entry, owner }
    }

    pub fn reserve(self) -> Unique<'a, T> {
        let this = mem::ManuallyDrop::new(self);
        unsafe {
            this.entry
                .as_ref()
                .state
                .set(mem::MaybeUninit::new(ptr::from_ref(this.owner).cast_mut()))
        };
        Unique {
            entry: this.entry,
            owner: marker::PhantomData,
        }
    }
}

impl<T> Drop for Vacant<'_, T> {
    fn drop(&mut self) {
        unsafe { Entry::recycle(self.entry, &self.owner.free) };
    }
}

impl<T, P: Policy<T>> Unique<'_, T, P> {
    pub fn get(&self) -> pin::Pin<&T> {
        // SAFETY: the owned entry is structurally pinned for the retained borrow.
        unsafe { pin::Pin::new_unchecked(&self.entry.as_ref().value) }
    }
}

impl<'a, T> Unique<'a, T> {
    pub fn get_mut(&mut self) -> pin::Pin<&mut T> {
        // SAFETY: the owned entry is structurally pinned for the retained mutable borrow.
        unsafe { pin::Pin::new_unchecked(&mut self.entry.as_mut().value) }
    }

    /// # Safety
    /// This pool has at least one recycled or unissued entry at this call.
    pub unsafe fn take(owner: &'a recycle::Header<T>) -> Self {
        let slot = match Vacant::recycled(owner) {
            Some(slot) => slot,
            // SAFETY: the reserved entry is unissued when the free list is empty.
            None => unsafe { Vacant::unissued(owner, owner.unissued_end.get()) },
        };
        slot.reserve()
    }

    /// Transfers this reservation without recycling its slot.
    pub fn into_raw(self) -> ptr::NonNull<Entry<T>> {
        mem::ManuallyDrop::new(self).entry
    }

    /// # Safety
    /// The original Store's allocation and initialized slot stay live for 'a.
    /// This is its sole unrecycled default-policy reservation, with no value loan.
    pub unsafe fn from_raw(entry: ptr::NonNull<Entry<T>>) -> Self {
        Self {
            entry,
            owner: marker::PhantomData,
        }
    }
}

impl<'a, T> Unique<'a, Resident<T>, Initialized> {
    pub fn freeze(self) -> Shared<'a, T> {
        // SAFETY: begin/into_unique retain an initialized value with an empty reference domain.
        unsafe { crate::mem::raw::Edge::activate(self.get().get_ref()) };
        let this = mem::ManuallyDrop::new(self);
        Shared {
            // SAFETY: activation transfers one counted edge to the same transparent slot view.
            entry: unsafe { crate::mem::raw::Owner::from_raw(this.entry.cast()) },
            owner: marker::PhantomData,
        }
    }

    pub fn freeze_pair(self) -> (Shared<'a, T>, Shared<'a, T>) {
        // SAFETY: this unique view owns the empty domain and publishes exactly two edges.
        unsafe { crate::mem::raw::Edge::start_pair(self.get().get_ref()) };
        let this = mem::ManuallyDrop::new(self);
        (
            Shared {
                // SAFETY: activation transfers one counted edge to the same transparent slot view.
                entry: unsafe { crate::mem::raw::Owner::from_raw(this.entry.cast()) },
                owner: marker::PhantomData,
            },
            Shared {
                // SAFETY: activation transfers one counted edge to the same transparent slot view.
                entry: unsafe { crate::mem::raw::Owner::from_raw(this.entry.cast()) },
                owner: marker::PhantomData,
            },
        )
    }
}

impl<T, P: Policy<T>> Drop for Unique<'_, T, P> {
    fn drop(&mut self) {
        P::retire(Terminal {
            entry: self.entry,
            owner: marker::PhantomData,
        });
    }
}

impl<'a, T> Shared<'a, T> {
    /// # Safety
    /// The exact initialized entry must stay live for every use of the result.
    pub unsafe fn value_ptr(entry: ptr::NonNull<Entry<Resident<T>>>) -> ptr::NonNull<T> {
        // SAFETY: both value wrappers preserve T's address at this exact field offset.
        unsafe {
            entry
                .byte_add(mem::offset_of!(Entry<Resident<T>>, value.value))
                .cast()
        }
    }

    /// Transfers this counted edge without changing its reference count.
    pub fn into_raw(self) -> ptr::NonNull<Entry<Resident<T>>> {
        self.entry.into_raw().cast()
    }

    /// # Safety
    /// This is one unreleased edge from into_raw in the same live Store.
    /// The initialized allocation and count must remain valid for 'a.
    pub unsafe fn from_raw(entry: ptr::NonNull<Entry<Resident<T>>>) -> Self {
        Self {
            // SAFETY: the exact transferred edge and initialized target stay live.
            entry: unsafe { crate::mem::raw::Owner::from_raw(entry.cast()) },
            owner: marker::PhantomData,
        }
    }

    pub fn try_clone(&self) -> Result<Self, rc::Error> {
        Ok(Self {
            entry: self.entry.try_clone()?,
            owner: marker::PhantomData,
        })
    }

    /// Consumes this edge and returns the initialized slot only on the last release.
    pub fn into_unique(self) -> Option<Unique<'a, Resident<T>, Initialized>> {
        let entry = self.entry.into_raw();
        // SAFETY: the consumed Shared retains one live edge in this exact allocation.
        match unsafe { crate::mem::raw::Edge::release(entry.as_ref()) } {
            rc::Release::Shared => None,
            rc::Release::Last => Some(Unique {
                entry: entry.cast(),
                owner: marker::PhantomData,
            }),
        }
    }

    pub fn try_unique(self) -> Result<Unique<'a, Resident<T>, Initialized>, Self> {
        if !crate::mem::raw::Edge::is_unique(&*self.entry) {
            return Err(self);
        }
        let entry = self.entry.into_raw();
        unsafe { crate::mem::raw::Edge::retire(entry.as_ref()) };
        Ok(Unique {
            entry: entry.cast(),
            owner: marker::PhantomData,
        })
    }
}

impl<'owner, T> Unique<'owner, Resident<T>> {
    pub fn begin(mut self, value: T) -> Unique<'owner, Resident<T>, Initialized> {
        // SAFETY: this unique reservation owns the vacant value field until publication.
        unsafe { self.entry.as_mut() }.value.value.write(value);
        let this = mem::ManuallyDrop::new(self);
        Unique {
            entry: this.entry,
            owner: marker::PhantomData,
        }
    }

    pub fn commit(self, value: T) -> Shared<'owner, T> {
        self.begin(value).freeze()
    }
}

impl<T> ops::Deref for Unique<'_, Resident<T>, Initialized> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        unsafe { self.get().get_ref().value.assume_init_ref() }
    }
}

impl<T> ops::DerefMut for Unique<'_, Resident<T>, Initialized> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        unsafe { self.entry.as_mut().value.value.assume_init_mut() }
    }
}

impl<T> ops::Deref for Shared<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        unsafe { Self::value_ptr(self.entry.as_ptr().cast()).as_ref() }
    }
}

/// Physical pool slot; its value is the first field for native pointer round trips.
#[derive(Debug)]
#[repr(C)]
pub struct Entry<T> {
    pub(in crate::depot::arena::pool) value: T,
    pub(in crate::depot::arena::pool) state: cell::Cell<mem::MaybeUninit<*mut recycle::Header<T>>>,
}

/// Counted view of the same initialized shared-value slot.
#[derive(Debug)]
#[repr(transparent)]
pub struct Counted<T> {
    entry: Entry<Resident<T>>,
}

// SAFETY: this view retains an initialized value and its original pool owner
// until the final counted edge transfers the slot to its retirement policy.
unsafe impl<T> crate::mem::raw::Target for Counted<T> {
    unsafe fn destroy(pointer: ptr::NonNull<Self>) {
        <Initialized as Policy<Resident<T>>>::retire(Terminal {
            entry: pointer.cast(),
            owner: marker::PhantomData,
        });
    }
}

pub struct Terminal<'a, T> {
    pub(in crate::depot::arena::pool) entry: ptr::NonNull<Entry<T>>,
    pub(in crate::depot::arena::pool) owner: marker::PhantomData<&'a recycle::Header<T>>,
}

impl<T> Terminal<'_, T> {
    pub(crate) fn recycle(self) {
        // SAFETY: this terminal entry retains its initialized owner's original loan.
        let owner = unsafe { &*self.entry.as_ref().state.get().assume_init() };
        unsafe { Entry::recycle(self.entry, &owner.free) };
    }
}

impl<T> Entry<T> {
    pub(in crate::depot::arena::pool) unsafe fn recycle(
        entry: ptr::NonNull<Self>,
        free: &cell::Cell<*mut Self>,
    ) {
        unsafe {
            entry
                .as_ref()
                .state
                .set(mem::MaybeUninit::new(free.replace(entry.as_ptr()).cast()))
        };
    }
}

// SAFETY: the transparent view preserves the initialized entry's exact reference domain.
unsafe impl<T> crate::mem::raw::Edge for Counted<T> {
    fn count(&self) -> &crate::mem::raw::Count {
        crate::mem::raw::Edge::count(&self.entry.value)
    }
}
