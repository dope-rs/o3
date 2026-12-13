use crate::depot::{
    self,
    arena::linked::{self, head},
};
use std::mem;

/// Insertion cursor with only predecessor and current positions.
pub struct Cursor<'a, T, Tag> {
    store: &'a linked::raw::Store<T>,
    state: &'a mut head::List<Tag>,
    previous: linked::raw::Index<Tag>,
    current: linked::raw::Index<Tag>,
}

impl<'a, T, Tag> Cursor<'a, T, Tag> {
    /// # Safety
    /// The state owns one acyclic live partition in this exact store.
    pub(in crate::depot) const unsafe fn new(
        store: &'a linked::raw::Store<T>,
        state: &'a mut head::List<Tag>,
    ) -> Self {
        Self {
            store,
            current: state.head,
            state,
            previous: linked::raw::Index::NONE,
        }
    }

    pub fn current(&self) -> Option<&T> {
        let current = self.current;
        if current == linked::raw::Index::NONE {
            return None;
        }
        Some(unsafe { self.store.value(current) })
    }

    pub fn advance(&mut self) {
        let current = self.current;
        if current.get().is_none() {
            return;
        }
        self.previous = current;
        self.current = unsafe { self.store.next(current) };
    }

    pub fn insert_from(
        proof: depot::raw::Proof<(&mut Self, Credit<'_, '_, T, Tag>), linked::Same>,
        value: T,
    ) {
        let (cursor, credit) = proof.into_inner();
        let debit = linked::raw::Reserve::spend(credit);
        let (_, inserted) = unsafe { debit.place::<T, Tag, 0>(cursor.current, value) };
        if cursor.previous.get().is_none() {
            cursor.state.head = inserted;
        } else {
            unsafe { cursor.store.set_next(cursor.previous, inserted) };
        }
        cursor.previous = inserted;
    }
}

const _: () = assert!(mem::size_of::<Cursor<'_, u64, ()>>() == 3 * mem::size_of::<usize>());

type Credit<'s, 'a, T, Tag> = depot::raw::Proof<
    &'s mut linked::raw::Reserve<T, &'a linked::raw::Store<T>, Tag>,
    linked::Available,
>;

pub(crate) struct Drain<'a, T, Tag = ()> {
    store: &'a linked::raw::Store<T>,
    next: linked::raw::Index<Tag>,
}

impl<'a, T, Tag> Drain<'a, T, Tag> {
    /// # Safety
    /// Transfer the complete, disjoint, tracked partition starting at `next` in this store.
    pub(crate) unsafe fn new(
        store: &'a linked::raw::Store<T>,
        next: linked::raw::Index<Tag>,
    ) -> Self {
        Self { store, next }
    }
}

impl<'a, T, Tag> Iterator for Drain<'a, T, Tag> {
    type Item = linked::raw::Live<T, &'a linked::raw::Store<T>, Tag>;

    fn next(&mut self) -> Option<Self::Item> {
        let head = self.next;
        head.get()?;
        // SAFETY: keep the next before transferring this initialized slot and its return right.
        self.next = unsafe { self.store.next(head) };
        Some(unsafe { linked::raw::Live::detached(self.store, head) })
    }
}

impl<T, Tag> Drop for Drain<'_, T, Tag> {
    fn drop(&mut self) {
        for _ in self {}
    }
}

const _: () = assert!(
    mem::size_of::<depot::raw::Front<'_, '_, u64, true, head::List, ()>>()
        == 2 * mem::size_of::<usize>()
);
