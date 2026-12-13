use std::{cell::Cell, marker::PhantomData, num::NonZero, ptr};

use crate::{
    depot::{
        Bounds, capacity,
        queue::{
            links,
            resident::{self, fifo, sealed::Rows},
        },
    },
    mem::quota::{Admission, Ledger},
};

pub struct Table<W: Copy, D> {
    rows: Rows<resident::raw::Entry<W>>,
    owner: D,
    draining: Cell<bool>,
}

pub struct Scoped<'scope, W: Copy, D> {
    table: Table<W, D>,
    brand: PhantomData<fifo::Scope<'scope>>,
}

#[derive(Clone, Copy)]
pub struct Slot<'a, W: Copy, D> {
    table: &'a Table<W, D>,
    key: links::Index,
}

pub struct Registration<'a, W: Copy, D>(Slot<'a, W, D>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Conflict {
    Active,
    Draining,
    Occupied,
}

impl<W: Copy, D> Table<W, D> {
    pub fn try_new(owner: D, size: usize) -> Result<Self, resident::Error> {
        let count = capacity::Count::try_from(size).map_err(resident::Error::Capacity)?;
        Self::try_count(owner, count)
    }

    fn try_count(owner: D, count: capacity::Count) -> Result<Self, resident::Error> {
        Ok(Self {
            rows: Rows::try_new::<false>(count)?,
            owner,
            draining: Cell::new(false),
        })
    }

    pub fn owner(&self) -> &D {
        &self.owner
    }

    pub fn try_slot(&self, index: usize) -> Result<Slot<'_, W, D>, Bounds> {
        let capacity = self.rows.entries.len();
        let key = links::Index::within(index, capacity as u32).ok_or(Bounds { index, capacity })?;
        Ok(Slot { table: self, key })
    }

    pub fn has_waiters(&self) -> bool {
        !self.rows.entries.state().is_empty()
    }

    pub fn begin_drain(&self) {
        self.draining.set(true);
    }

    pub fn is_draining(&self) -> bool {
        self.draining.get()
    }

    pub fn drain_one<Tag>(&self, credit: &Ledger<Tag>) -> Admission<W> {
        if !self.is_draining() {
            return Admission::Empty;
        }
        let Some(key) = self.rows.entries.state().first() else {
            self.draining.set(false);
            return Admission::Empty;
        };
        if credit.take().is_err() {
            return Admission::Exhausted;
        }
        Admission::Item(self.remove::<true>(&self.rows.view(key)))
    }

    fn remove<const FRONT: bool>(
        &self,
        view: &resident::raw::View<'_, resident::raw::Entry<W>>,
    ) -> W {
        self.rows.detach::<FRONT>(view).park();
        unsafe { view.take() }
    }
}

impl<'scope, W: Copy, D> Scoped<'scope, W, D> {
    pub fn try_new(
        owner: D,
        lanes: &resident::Lanes<W, fifo::Scope<'scope>>,
    ) -> Result<Self, resident::Error> {
        let count = capacity::Count::new(lanes.storage.extent().lanes.get() - 1);
        Ok(Self {
            table: Table::try_count(owner, count)?,
            brand: PhantomData,
        })
    }

    pub fn slot(&self, index: fifo::Compact<'scope>) -> Slot<'_, W, D> {
        Slot {
            table: &self.table,
            key: links::Index::from(NonZero::<u32>::from(index.get())),
        }
    }
}

impl<'a, W: Copy, D> Slot<'a, W, D> {
    pub fn owner(&self) -> &'a D {
        self.table.owner()
    }

    pub fn index(&self) -> usize {
        self.key.get()
    }

    pub fn try_register(self, value: W) -> Result<Registration<'a, W, D>, Conflict> {
        self.try_keep(None, value)?;
        Ok(Registration(self))
    }

    pub fn try_rearm(self, wait: &Registration<'_, W, D>, value: W) -> Result<(), Conflict> {
        self.try_keep(Some(wait), value)
    }

    fn try_keep(&self, wait: Option<&Registration<'_, W, D>>, value: W) -> Result<(), Conflict> {
        if self.table.is_draining() {
            return Err(Conflict::Draining);
        }
        let rows = &self.table.rows;
        let view = rows.view(self.key);
        let linked = match wait {
            Some(Registration(other)) => {
                if !ptr::eq(other.table, self.table) || other.key != self.key {
                    return Err(Conflict::Active);
                }
                self.key.is_linked(view.hook())
            }
            None => {
                if !view.hook().is_vacant(self.index()) {
                    return Err(Conflict::Occupied);
                }
                false
            }
        };
        view.initialize(value);
        if !linked {
            rows.append(&view);
        }
        Ok(())
    }

    pub fn take(self) -> Option<W> {
        let view = self.table.rows.view(self.key);
        if !self.key.is_linked(view.hook()) {
            return None;
        }
        Some(self.table.remove::<false>(&view))
    }
}

impl<W: Copy, D> Drop for Registration<'_, W, D> {
    fn drop(&mut self) {
        let rows = &self.0.table.rows;
        let view = rows.view(self.0.key);
        if view.try_unpark().is_none() {
            rows.detach::<false>(&view).idle();
        }
    }
}
