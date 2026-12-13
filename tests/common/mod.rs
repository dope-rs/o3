use std::{borrow::Borrow, cell::Cell, num::NonZero, ops::ControlFlow};

use clap::{Command, arg, value_parser};
use o3::{alloc::array, buffer::storage::provided::native, mem::slot};

pub mod alloc;
pub mod buffer;
pub mod depot;
pub mod erase;
pub mod mem;
pub mod turn;

pub struct Cases(Option<NonZero<usize>>);

impl Cases {
    pub fn try_read() -> Result<Self, clap::Error> {
        let mut args = Command::new("o3")
            .arg(
                arg!(--cases <COUNT>)
                    .env("O3_TEST_CASES")
                    .value_parser(value_parser!(NonZero<usize>)),
            )
            .try_get_matches_from(["o3"])?;
        Ok(Self(args.remove_one("cases")))
    }

    pub fn limit(&self, full: usize) -> usize {
        self.0.map_or(full, |n| n.get().min(full))
    }
}

pub struct Owner<'a> {
    pub drops: Counted<&'a Cell<Option<usize>>>,
    pub value: usize,
}

#[derive(Debug)]
pub struct Order<'a>(pub &'a Cell<Option<u64>>, pub u64);

pub struct Access;
pub struct Quiescent;

impl native::raw::Dependent for Order<'_> {
    type Access = Access;
    type Quiescent = Quiescent;
}

impl<'a> Order<'a> {
    pub fn fill(
        mut guard: array::raw::Fill<slot::Vacant<'_, [Self; 3]>>,
        order: &'a Cell<Option<u64>>,
        fail: bool,
    ) -> Result<[Self; 3], u64> {
        loop {
            let vacant = match guard.next() {
                ControlFlow::Break(full) => return Ok(full.into_inner()),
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

pub struct Projection<'a> {
    pub drops: Counted<&'a Cell<Option<usize>>>,
    pub calls: &'a Cell<Option<usize>>,
    pub data: Result<usize, usize>,
}

impl slot::Lend<Self> for Projection<'_> {
    type View<'a>
        = &'a usize
    where
        Self: 'a;
    type Error = usize;

    fn try_view(value: &Self) -> Result<Self::View<'_>, Self::Error> {
        bump(value.calls);
        value.data.as_ref().map_err(Clone::clone)
    }
}
