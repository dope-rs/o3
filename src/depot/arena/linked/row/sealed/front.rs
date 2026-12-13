use std::mem;

use crate::{
    depot::{
        self,
        arena::linked::{
            fifo::ends,
            row::sealed::{Ends, Index, Node, Rows},
        },
        queue::pool::fair::credit::{Accounts, Row},
    },
    mem::slot,
};

type Account<'s> = Row<'s, Accounts<Ends>, Ends>;

pub struct Front<'s, 't, 'd, T, L: Copy> {
    pub(super) rows: &'s Rows<'d, T, (), L>,
    pub(super) account: Account<'s>,
    pub(super) index: Index,
    pub(super) node: &'t mut Node<T, (), L>,
}

impl<T, L: Copy> Front<'_, '_, '_, T, L> {
    pub fn get(&self) -> &T {
        unsafe { &self.node.value.assume_init_ref().0 }
    }

    pub fn into_inner(mut self) -> T {
        let value = self.body().into_inner().0;
        self.release();
        mem::forget(self);
        value
    }

    pub fn restore(self) {
        let links = &self.account.state().0;
        self.node.left = Some(unsafe { self.node.wire.assume_init() });
        ends::Cell::push_front(unsafe {
            depot::raw::Proof::insert(links, self.index, self.node.next)
        });
        mem::forget(self);
    }

    fn body(&mut self) -> slot::Occupied<'_, (T, ())> {
        unsafe { slot::raw::Guard::assume_init(slot::Vacant::new(&mut self.node.value)) }
    }

    fn release(&mut self) {
        let resident = unsafe { self.node.resident.assume_init() };
        self.rows.recycle(self.node, self.index);
        self.account.release([1, resident]);
    }
}

impl<T, L: Copy> Drop for Front<'_, '_, '_, T, L> {
    fn drop(&mut self) {
        drop(self.body());
        self.release();
    }
}
