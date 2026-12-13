use std::{cell::Cell, mem, rc::Rc};

use o3::alloc::{self, array, plane};

pub mod owner;
pub mod system;
pub mod tail;

#[repr(align(256))]
#[derive(Clone, Copy)]
pub struct AlignedZst;

#[repr(align(64))]
pub struct AlignedUnit;

#[repr(align(64))]
pub struct Aligned(pub u8);

#[repr(align(64))]
pub struct Header(pub u32);

pub struct Rows;

impl array::raw::Plane for Rows {
    type Item = u64;
    const COUNT: usize = 3;
}

impl Rows {
    pub fn roots<'a, E: alloc::raw::Shape<Root = owner::Owner<'a>>>(
        memory: alloc::raw::Uninit<E>,
        drops: &'a Cell<Option<usize>>,
        owner: &Rc<()>,
    ) -> Option<alloc::raw::Uninit<E, ((), plane::Root)>> {
        let mut fill = memory.fill::<plane::Root>();
        for index in 0..3 {
            let vacant = fill.next().continue_value()?;
            assert_eq!(Rc::strong_count(owner), 1);
            assert_eq!(vacant.index(), index);
            fill = vacant.insert(owner::Owner::new(drops, index + 1));
        }
        fill.next().break_value()
    }

    pub fn fill<T, S>(
        block: array::raw::Block<mem::MaybeUninit<T>, usize, S>,
        values: impl Iterator<Item = T>,
    ) -> Option<array::raw::Block<T, usize, S>> {
        let mut fill = array::raw::Fill::new(block);
        for (index, value) in values.enumerate() {
            let vacant = fill.next().continue_value()?;
            assert_eq!(vacant.index(), index);
            fill = vacant.insert(value);
        }
        fill.next().break_value()
    }
}

pub struct Wrapped {
    pub block: array::raw::Block<mem::MaybeUninit<Box<u64>>, usize, (usize, usize)>,
}

impl Drop for Wrapped {
    fn drop(&mut self) {
        let (head, len) = *self.block.state();
        let cap = self.block.len();
        for index in 0..len {
            // SAFETY: terminal ownership retires each initialized entry once.
            unsafe { self.block[(head + index) % cap].assume_init_drop() };
        }
    }
}
