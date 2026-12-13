use std::{cell::Cell, mem};

use crate::common::Counted;
use o3::{
    base::cell::region::Seed,
    depot::arena::{
        flight::{Backing, Drain, Port, Wire},
        slab::Vacancy,
    },
};

pub mod linked;
pub mod pool;
pub mod slab;

pub enum Tag {}

pub struct Borrowed<'a>(pub &'a u8);

pub struct Resident<'a> {
    pub name: &'a str,
    pub drops: &'a Cell<usize>,
}

impl AsRef<str> for Resident<'_> {
    fn as_ref(&self) -> &str {
        self.name
    }
}

impl Drop for Resident<'_> {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
    }
}

pub struct Item {
    pub id: u8,
    pub revision: u64,
}

impl Item {
    pub fn hash(id: u8) -> u64 {
        u64::from(id % 4) | 15
    }
}

type Echo = Wire<u8, 3, 2>;
type Value<'d> = Counted<&'d Cell<Option<usize>>>;

pub struct Grants(pub [Echo; 4]);

impl Grants {
    pub fn try_new<'d>(
        group: &mut Backing<'d, (), u8, 3, 2, Value<'d>>,
        port: &Port<'d, (), u8, 3, 2, Echo, ()>,
        drops: &'d Cell<Option<usize>>,
    ) -> Result<Self, Vacancy> {
        let mut grant = |value| {
            Seed::scope(group, |seed, group| {
                let (place, slot) = group.place(seed)?;
                let staged = place.stage(value, slot.insert(Counted(drops)), &port.issue());
                let wire = staged.wire();
                if value == 4 {
                    mem::forget(staged);
                } else {
                    staged.commit();
                }
                Ok::<_, Vacancy>(wire)
            })
        };
        Ok(Self([grant(1)?, grant(2)?, grant(3)?, grant(4)?]))
    }
}

pub enum Receipt<'a, 'd> {
    Plain(Echo),
    Nested(
        Echo,
        &'a Port<'d, (), u8, 3, 2, Self, ()>,
        &'a Drain<'d, (), u8, 3, 2>,
    ),
}

impl From<Receipt<'_, '_>> for Echo {
    fn from(receipt: Receipt<'_, '_>) -> Self {
        match receipt {
            Receipt::Plain(wire) => wire,
            Receipt::Nested(wire, port, drain) => {
                if let Some(done) = port.bind(drain, Receipt::Plain(wire)) {
                    done.last();
                }
                wire
            }
        }
    }
}
