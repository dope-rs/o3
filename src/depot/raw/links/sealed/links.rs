use std::{cell::Cell, mem, pin::Pin, ptr::NonNull};

use crate::depot;

type Pointer<T> = Option<NonNull<depot::raw::Entry<T>>>;

/// The reciprocal links of an intrusive FIFO, without length tracking.
#[repr(C)]
pub struct Links<T> {
    previous: Cell<Pointer<T>>,
    next: Cell<Pointer<T>>,
}

impl<T> Default for Links<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Links<T> {
    pub const fn new() -> Self {
        Self {
            previous: Cell::new(None),
            next: Cell::new(None),
        }
    }

    pub fn front(&self) -> Option<Pin<&depot::raw::Entry<T>>> {
        // SAFETY: linked entries remain pinned and live through removal.
        Some(unsafe { Pin::new_unchecked(self.next.get()?.as_ref()) })
    }

    /// Selects the head for a conditional removal under the same exclusive loan.
    pub fn head(&mut self) -> Option<depot::raw::Current<'_, T>> {
        Some(depot::raw::Current {
            owner: self,
            entry: self.front()?,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.next.get().is_none()
    }

    pub fn pop_front(&self) -> Option<Pin<&depot::raw::Entry<T>>> {
        let entry = self.front()?;
        unsafe { self.remove::<true>(entry) };
        Some(entry)
    }

    unsafe fn neighbor(&self, item: Pointer<T>) -> &Self {
        match item {
            Some(node) => &unsafe { node.as_ref() }.links,
            None => self,
        }
    }

    /// Links one pinned entry at the back.
    /// # Safety
    /// The entry is unlinked and remains pinned and live through removal and outstanding loans.
    pub unsafe fn push_back(&self, entry: Pin<&depot::raw::Entry<T>>) {
        let node = entry.get_ref();
        let item = Some(NonNull::from(node));
        let previous = self.previous.get();
        node.links.previous.set(previous);
        node.links.next.set(None);
        unsafe { self.neighbor(previous) }.next.set(item);
        self.previous.set(item);
    }

    /// Unlinks without moving the value; insertion overwrites the detached links.
    /// # Safety
    /// The pinned entry is linked in this exact list and is the head when FRONT.
    pub unsafe fn remove<const FRONT: bool>(&self, entry: Pin<&depot::raw::Entry<T>>) {
        let previous = if FRONT {
            None
        } else {
            entry.links.previous.get()
        };
        let next = entry.links.next.get();
        unsafe { self.neighbor(previous) }.next.set(next);
        unsafe { self.neighbor(next) }.previous.set(previous);
    }
}

const _: () = assert!(mem::size_of::<Links<usize>>() == 2 * mem::size_of::<usize>());
