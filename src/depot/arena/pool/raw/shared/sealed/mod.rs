use crate::{
    depot::arena::pool::{
        self,
        shared::{Initialized, Resident},
    },
    mem::{self, rc},
};

mod deref;

#[derive(Debug)]
#[repr(transparent)]
pub struct Shared<'a, T> {
    pub(in crate::depot::arena::pool::raw) entry: mem::raw::Owner<pool::raw::Counted<T, &'a T>>,
}

impl<'a, T> Shared<'a, T> {
    /// # Safety
    /// Keep the original store live through every use and drop of this edge and its descendants.
    pub unsafe fn detach(self) -> mem::raw::Owner<pool::raw::Counted<T>> {
        unsafe { mem::raw::Owner::from_raw(self.entry.into_raw().cast()) }
    }

    /// # Safety
    /// Keep the original store live through 'a and end all conflicting loans before attachment.
    pub unsafe fn attach(entry: mem::raw::Owner<pool::raw::Counted<T>>) -> Self {
        Self {
            entry: unsafe { mem::raw::Owner::from_raw(entry.into_raw().cast()) },
        }
    }

    pub fn value<B>(entry: &mem::raw::Owner<pool::raw::Counted<T, B>>) -> &T {
        unsafe { entry.entry.value.value.assume_init_ref() }
    }

    /// Transfers this edge to a shorter borrow of the same store.
    pub fn shorten<'short>(self) -> Shared<'short, T>
    where
        'a: 'short,
    {
        // SAFETY: the same edge is reattached immediately, shortening only its store loan.
        unsafe { Shared::attach(self.detach()) }
    }

    pub fn try_clone(&self) -> Result<Self, rc::Error> {
        Ok(Self {
            entry: self.entry.try_clone()?,
        })
    }

    /// Consumes this edge and returns the initialized slot only on the last release.
    pub fn into_unique(self) -> Option<pool::raw::Unique<'a, Resident<T>, Initialized>> {
        let entry = self.entry.into_raw();
        // SAFETY: the consumed Shared retains one live edge in this exact allocation.
        match unsafe { mem::raw::Edge::release(entry.as_ref()) } {
            rc::Release::Shared => None,
            rc::Release::Last => Some(unsafe { pool::raw::Unique::from_entry(entry.cast()) }),
        }
    }

    pub fn try_unique(self) -> Result<pool::raw::Unique<'a, Resident<T>, Initialized>, Self> {
        if !mem::raw::Edge::is_unique(&*self.entry) {
            return Err(self);
        }
        let entry = self.entry.into_raw();
        unsafe { mem::raw::Edge::retire(entry.as_ref()) };
        Ok(unsafe { pool::raw::Unique::from_entry(entry.cast()) })
    }
}
