use std::{cell::Cell, marker::PhantomData, ptr};

use crate::depot::{
    capacity,
    queue::{
        links,
        resident::{self, sealed::Rows},
    },
};

const PRESENT: u64 = 1;

struct Value<W> {
    item: resident::raw::Entry<W>,
    epoch: Cell<u64>,
}

impl<W> Default for Value<W> {
    fn default() -> Self {
        Self {
            item: resident::raw::Entry::default(),
            epoch: Cell::new(0),
        }
    }
}

pub struct Registry<W: Copy> {
    rows: Rows<Value<W>>,
    free: links::Free,
    cursor: Cell<Option<links::Index>>,
    epoch: Cell<u64>,
    draining: Cell<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "a rejected registration must be handled"]
pub enum Refusal {
    Active,
    Full,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step<W> {
    Idle,
    Item(W),
}

#[repr(transparent)]
pub struct Subscription<'a, W: Copy>(
    Option<(&'a Registry<W>, links::Index)>,
    PhantomData<Cell<&'a ()>>,
);

impl<'a, W: Copy> Subscription<'a, W> {
    pub const fn new() -> Self {
        Self(None, PhantomData)
    }
}

impl<W: Copy> Default for Subscription<'_, W> {
    fn default() -> Self {
        Self::new()
    }
}

impl<W: Copy> Drop for Subscription<'_, W> {
    fn drop(&mut self) {
        if let Some((owner, key)) = self.0 {
            let view = owner.rows.view(key);
            if owner.cursor.get() == Some(key) {
                owner.cursor.set(view.hook().next_index());
            }
            let vacant = owner.rows.detach::<false>(&view);
            if owner.rows.entries.state().is_empty() {
                owner.draining.set(owner.epoch.get());
            }
            owner.free.recycle(vacant);
        }
    }
}

impl<W: Copy> Registry<W> {
    pub fn try_new(size: usize) -> Result<Self, resident::Error> {
        let count = capacity::Count::try_from(size).map_err(resident::Error::Capacity)?;
        Ok(Self {
            rows: Rows::try_new::<true>(count)?,
            free: links::Free::seeded(size),
            cursor: Cell::new(None),
            epoch: Cell::new(0),
            draining: Cell::new(0),
        })
    }

    pub fn try_keep<'a>(&'a self, wait: &mut Subscription<'a, W>, value: W) -> Result<(), Refusal> {
        let view = match wait.0 {
            Some((owner, key)) => {
                if !ptr::eq(owner, self) {
                    return Err(Refusal::Active);
                }
                self.rows.view(key)
            }
            None => {
                let view =
                    unsafe { resident::raw::View::reserve_back(&self.free, &self.rows.entries) }
                        .ok_or(Refusal::Full)?;
                self.rows.append(&view);
                wait.0 = Some((self, *view.key()));
                view
            }
        };
        view.item.initialize(value);
        view.epoch.set(self.epoch.get() | PRESENT);
        Ok(())
    }

    pub fn publish(&self) {
        let epoch = self.epoch.get().wrapping_add(2);
        let epoch = if epoch == 0 {
            for row in self.rows.entries.iter() {
                row.epoch.set(row.epoch.get() & PRESENT);
            }
            self.draining.set(0);
            2
        } else {
            epoch
        };
        self.epoch.set(epoch);
        if self.cursor.get().is_none() {
            self.draining.set(epoch);
            self.cursor.set(self.rows.entries.state().first());
        }
    }

    pub fn has_pending(&self) -> bool {
        self.cursor.get().is_some() || self.draining.get() != self.epoch.get()
    }

    pub fn step(&self) -> Option<Step<W>> {
        if self.cursor.get().is_none() && self.draining.get() != self.epoch.get() {
            self.draining.set(self.epoch.get());
            self.cursor.set(self.rows.entries.state().first());
        }
        let view = self.rows.view(self.cursor.get()?);
        self.cursor.set(view.hook().next_index());
        let old = view.epoch.get();
        let epoch = self.draining.get();
        if old >= epoch {
            return Some(Step::Idle);
        }
        view.epoch.set(epoch);
        Some(if old & PRESENT == 0 {
            Step::Idle
        } else {
            Step::Item(unsafe { view.item.take() })
        })
    }
}

const _: () = {
    assert!(size_of::<Registry<u64>>() == 6 * size_of::<usize>());
    assert!(size_of::<Subscription<'static, usize>>() == 2 * size_of::<usize>());
    assert!(align_of::<Subscription<'static, usize>>() == align_of::<usize>());
};
