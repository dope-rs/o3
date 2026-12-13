use o3::depot::arena::slab;

pub mod external;

pub enum Short {}

pub enum Tag {}

#[repr(align(64))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Aligned(pub u8);

pub enum Sent {}

pub struct Slot<'a> {
    table: &'a mut slab::Store<u64>,
}

impl<'a> Slot<'a> {
    pub fn new(table: &'a mut slab::Store<u64>) -> Self {
        Self { table }
    }

    pub fn into_owner(self) -> &'a mut slab::Store<u64> {
        self.table
    }

    pub fn owner(&self) -> &slab::Store<u64> {
        self.table
    }
}
