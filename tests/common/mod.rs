use std::{borrow::Borrow, cell::Cell, ops::ControlFlow};

use o3::depot::array::init;

pub mod alloc;
pub mod buffer;
pub mod depot;
pub mod mem;

pub struct Owner<'a> {
    pub drops: Counted<&'a Cell<Option<usize>>>,
    pub value: usize,
}

#[derive(Debug)]
pub struct Order<'a>(pub &'a Cell<Option<u64>>, pub u64);

impl<'a> Order<'a> {
    pub fn fill<const REVERSE: bool>(
        mut guard: init::Guard<'_, Self, 3, REVERSE>,
        order: &'a Cell<Option<u64>>,
        fail: bool,
    ) -> Result<[Self; 3], u64> {
        loop {
            let vacant = match guard.next() {
                ControlFlow::Break(full) => return Ok(full.into_array()),
                ControlFlow::Continue(vacant) => vacant,
            };
            let value = *vacant.get(&[1, 2, 3]);
            if fail && value == 3 {
                return Err(value);
            }
            guard = vacant.insert(Self(order, value));
        }
    }
}

impl Drop for Order<'_> {
    fn drop(&mut self) {
        self.0.set(
            self.0
                .get()
                .and_then(|order| order.checked_mul(10)?.checked_add(self.1)),
        );
    }
}

#[derive(Debug)]
pub struct Counted<C: Borrow<Cell<Option<usize>>>>(pub C);

impl<C: Borrow<Cell<Option<usize>>>> Drop for Counted<C> {
    fn drop(&mut self) {
        bump(self.0.borrow());
    }
}

fn bump(cell: &Cell<Option<usize>>) {
    cell.set(cell.get().and_then(|value| value.checked_add(1)));
}
