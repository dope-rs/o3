use std::{marker::PhantomData, num::NonZero};

use crate::{
    alloc,
    base::{marker::ThreadBound, num::Step},
    depot::{
        arena::slab::external::Key,
        capacity::{Count, Reason},
        map::keyed::{
            Selected,
            sealed::rows::{Growth, Rows, Vacancy},
        },
        queue::links::Index,
    },
};

pub struct Compact<T, G: Step, Tag> {
    pub(super) rows: Rows<T, G>,
    tag: PhantomData<*mut Tag>,
    _thread: ThreadBound,
}

impl<T, G: Step, Tag> Compact<T, G, Tag> {
    pub const SLOT_SIZE: usize = Rows::<T, G>::SLOT_SIZE;

    const fn new(rows: Rows<T, G>) -> Self {
        Self {
            rows,
            tag: PhantomData,
            _thread: ThreadBound::NEW,
        }
    }

    pub const fn empty() -> Self {
        Self::new(Rows::empty())
    }

    pub fn try_new(capacity: Count) -> Result<Self, alloc::Error> {
        Ok(Self::new(Rows::try_new(capacity)?))
    }

    pub const fn capacity(&self) -> Count {
        self.rows.capacity()
    }

    pub const fn available(&self) -> Count {
        self.rows.available()
    }

    pub fn try_grow(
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

    pub fn get(&self, key: Key<G, Tag>) -> Option<(Index, &T)> {
        let (index, epoch, value, _) = self.rows.select(key.index(), None)?;
        (epoch == key.generation()).then_some((index, value))
    }

    pub fn occupied(&mut self, key: Key<G, Tag>) -> Result<Occupied<'_, T, G, Tag>, &mut Self> {
        let Some((index, _)) = self.get(key) else {
            return Err(self);
        };
        Ok(Occupied { table: self, index })
    }

    pub fn vacant(&mut self) -> Option<Vacant<'_, T, G, Tag>> {
        self.reserve().ok()
    }

    pub(super) fn reserve(&mut self) -> Result<Vacant<'_, T, G, Tag>, &mut Self> {
        let Some(slot) = self.rows.probe() else {
            return Err(self);
        };
        Ok(Vacant { table: self, slot })
    }
}

pub struct Vacant<'a, T, G: Step, Tag> {
    table: &'a mut Compact<T, G, Tag>,
    slot: Vacancy,
}

impl<'a, T, G: Step, Tag> Vacant<'a, T, G, Tag> {
    pub fn index(&self) -> Index {
        self.slot.index()
    }

    pub fn insert<C>(self, context: C) -> Occupied<'a, T, G, Tag>
    where
        T: From<(Index, C)>,
    {
        let value = T::from((self.index(), context));
        let index = self.slot.store(&mut self.table.rows, (), value);
        Occupied {
            table: self.table,
            index,
        }
    }
}

pub struct Occupied<'a, T, G: Step, Tag> {
    table: &'a mut Compact<T, G, Tag>,
    index: Index,
}

impl<'a, T, G: Step, Tag> Occupied<'a, T, G, Tag> {
    pub fn release(self) -> &'a mut Compact<T, G, Tag> {
        self.table
    }

    pub fn key(&self) -> Key<G, Tag> {
        self.table.key_at(self.index)
    }

    pub fn index(&self) -> Index {
        self.index
    }

    pub fn get(&self) -> &T {
        Rows::project(Selected(&self.table.rows, self.index)).1
    }

    pub fn get_mut(&mut self) -> &mut T {
        Rows::update(Selected(&mut self.table.rows, self.index))
    }

    pub fn remove(self) -> T {
        Rows::take(Selected(&mut self.table.rows, self.index))
    }

    pub fn discard(self) -> &'a mut Compact<T, G, Tag> {
        Rows::discard(Selected(&mut self.table.rows, self.index));
        self.table
    }
}
