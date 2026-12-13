use std::{marker::PhantomData, num::NonZero};

use crate::{
    alloc,
    base::{marker::ThreadBound, num::Step},
    depot::{
        arena::slab::external::Key,
        capacity::{Count, Reason},
        map::keyed::{
            Selected,
            sealed::rows::{Growth, Rows},
        },
        queue::links::Index,
    },
};

pub(super) struct Compact<T, G: Step, Tag> {
    pub(super) rows: Rows<T, G>,
    tag: PhantomData<*mut Tag>,
    _thread: ThreadBound,
}

impl<T, G: Step, Tag> Compact<T, G, Tag> {
    pub(super) const SLOT_SIZE: usize = Rows::<T, G>::SLOT_SIZE;

    const fn new(rows: Rows<T, G>) -> Self {
        Self {
            rows,
            tag: PhantomData,
            _thread: ThreadBound::NEW,
        }
    }

    pub(super) const fn empty() -> Self {
        Self::new(Rows::empty())
    }

    pub(super) fn try_new(capacity: Count) -> Result<Self, alloc::Error> {
        Ok(Self::new(Rows::try_new(capacity)?))
    }

    pub(super) const fn capacity(&self) -> Count {
        self.rows.capacity()
    }

    pub(super) const fn available(&self) -> Count {
        self.rows.available()
    }

    pub(super) fn try_grow(
        &mut self,
        added: Count,
        limit: Count,
        floor: NonZero<u32>,
    ) -> Result<Option<Growth<'_, T, G, Tag>>, Reason> {
        let capacity = self.capacity().get();
        let used = capacity - self.available().get();
        let required = used.checked_add(added.get()).ok_or(Reason::Full)?;
        if required <= capacity {
            return if required <= limit.get() {
                Ok(None)
            } else {
                Err(Reason::Full)
            };
        }
        Growth::try_new(&mut self.rows, required, limit, floor).map(Some)
    }

    pub(super) fn key_at(&self, at: Index) -> Key<G, Tag> {
        Key::new(at.raw(), Rows::project(Selected(&self.rows, at)).0)
    }

    pub(super) fn get(&self, key: Key<G, Tag>) -> Option<(Index, &T)> {
        let (index, epoch, value, _) = self.rows.select(key.index(), None)?;
        (epoch == key.generation()).then_some((index, value))
    }
}
