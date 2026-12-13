use std::marker::PhantomData;

use crate::common::Order;
use o3::{
    depot::queue::indexed::fifo::resident::{Domain, Loan, Pair, Return, Run, Select},
    mem::slot::{Fork, Leaf},
};

pub struct Pairs<'a>(PhantomData<&'a ()>);

impl Pairs<'_> {
    pub fn start<'p, F>(run: &Run<'p, Self, F>) -> Select<'p, Self, <Self as Domain>::Shape> {
        let Some(slot) = run.next() else {
            unreachable!("queued")
        };
        let Some(selected) = slot.start() else {
            unreachable!("occupied")
        };
        selected
    }
}

impl<'a> Domain for Pairs<'a> {
    type Shape = Fork<
        Leaf<Pair<Order<'a>, Order<'a>>>,
        Fork<
            Leaf<Pair<u32, Order<'a>, Pair<u64, bool>>>,
            Leaf<Pair<usize, Order<'a>, Return<u128>>>,
        >,
    >;
    type Meta = u8;
    type Space = Option<Loan<'a, Pairs<'a>, Order<'a>, Order<'a>>>;
    const LAST: u32 = 0;
}
