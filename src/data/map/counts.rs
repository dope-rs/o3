use crate::{
    data::{line, map},
    proof::outcome,
    store::layout,
};
use std::{cell, hash, num, rc};

type Row<K> = line::Key<Shared<K>>;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Marked<K> {
    tag: u64,
    key: K,
}

impl<K> map::Coded for Marked<K> {
    fn code(&self) -> u64 {
        self.tag
    }
}

pub(super) struct Shared<K> {
    key: Marked<K>,
    more: u32,
}

pub(super) struct Table<K> {
    chart: map::Chart<Marked<Row<K>>, ()>,
    rows: line::Rows<Shared<K>, 1>,
    free: line::Stack<Shared<K>, 0>,
}

/// how many hold the same key at once
pub struct Counts<K, S> {
    table: rc::Rc<cell::RefCell<Table<K>>>,
    salt: S,
    more: u32,
}

struct Same<'a, K> {
    key: Marked<K>,
    rows: &'a line::Rows<Shared<K>, 1>,
}

impl<K> map::Coded for Same<'_, K> {
    fn code(&self) -> u64 {
        self.key.tag
    }
}

impl<K: Eq> map::Needle<Marked<Row<K>>> for Same<'_, K> {
    fn matches(&self, row: &Marked<Row<K>>) -> bool {
        row.tag == self.key.tag && self.rows[row.key].key.key == self.key.key
    }
}

impl<K> Table<K> {
    fn take(&mut self, key: Marked<K>, more: u32) -> Result<Row<K>, outcome::Depleted>
    where
        K: Copy + Eq,
    {
        use crate::data::map::Spot;
        let rows = &self.rows;
        match self.chart.pick(&Same { key, rows }) {
            Spot::Occupied(mut found) => {
                let row = found.key().key;
                let shared = &mut self.rows[row];
                if shared.more == more {
                    return Err(outcome::Depleted);
                }
                shared.more += 1;
                Ok(row)
            }
            Spot::Vacant(room) => {
                let tag = key.tag;
                let row = self.free.room(&mut self.rows)?;
                let key = row.push(Shared { key, more: 0 });
                room.put(Marked { tag, key }, ());
                Ok(key)
            }
            Spot::Full(_) => Err(outcome::Depleted),
        }
    }

    pub(super) fn release(&mut self, key: Row<K>) {
        let shared = &mut self.rows[key];
        if shared.more > 0 {
            shared.more -= 1;
            return;
        }
        let tag = shared.key.tag;
        if let Some(row) = self.chart.find(&Marked { tag, key }) {
            row.take();
        }
        self.free.push(&mut self.rows, key);
    }
}

impl<K: Copy + Eq + hash::Hash, S: hash::BuildHasher> Counts<K, S> {
    pub fn new(salt: S, limit: map::Limit, most: num::NonZeroU32) -> Result<Self, layout::Starved> {
        let table = Table {
            chart: map::Chart::new(limit)?,
            rows: line::Rows::new(limit)?,
            free: line::Stack::BLANK,
        };
        Ok(Self {
            table: rc::Rc::new(cell::RefCell::new(table)),
            salt,
            more: most.get() - 1,
        })
    }

    pub fn take(&mut self, key: K) -> Result<map::Permit<K>, outcome::Depleted> {
        let tag = self.salt.hash_one(key);
        let row = self
            .table
            .borrow_mut()
            .take(Marked { tag, key }, self.more)?;
        Ok(map::Permit {
            table: self.table.clone(),
            row,
        })
    }
}
