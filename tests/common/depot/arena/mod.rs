use std::cell::Cell;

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

#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    pub code: u32,
    pub observed: u64,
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
