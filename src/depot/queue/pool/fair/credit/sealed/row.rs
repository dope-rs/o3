use crate::{
    base::cell::region,
    depot::queue::pool::fair::credit,
    depot::queue::pool::fair::credit::sealed::{
        ledger::{Accounts, Position},
        waiters::{Admission, Queued, Tickets, WaitList},
    },
};
use std::{marker::PhantomData, num::NonZero, task::Poll};

type Cells<'d> = region::Cells<region::Identity<'d>>;
type Index = NonZero<u32>;

pub struct Row<'a, B, S> {
    book: &'a B,
    index: Position,
    state: PhantomData<&'a S>,
}

impl<B, S> Copy for Row<'_, B, S> {}
impl<B, S> Clone for Row<'_, B, S> {
    fn clone(&self) -> Self {
        *self
    }
}

pub trait Authority<'d, S> {
    fn accounts(&self) -> &Accounts<S>;

    fn acquire(
        &self,
        index: Position,
        gate: &mut Cells<'d>,
        amount: [u32; 2],
    ) -> Result<(), Admission>;

    fn settle<const REFRESH: bool>(&self, index: Position, gate: &mut Cells<'d>, amount: [u32; 2]);
}

pub trait Book<'d, S>: Authority<'d, S> + Sized {
    fn lane(&self, index: usize) -> Option<Row<'_, Self, S>> {
        if index >= self.accounts().width() {
            return None;
        }
        let index = Index::MIN.saturating_add(index as u32);
        Some(unsafe { credit::RawBook::lane_at(self, index) })
    }
}

pub(crate) trait RawBook<'d, S>: Book<'d, S> {
    unsafe fn lane_at(&self, index: Index) -> Row<'_, Self, S> {
        Row {
            book: self,
            index: Position(index),
            state: PhantomData,
        }
    }
}

impl<'d, S, B: Book<'d, S>> RawBook<'d, S> for B {}

impl<'d, S> Book<'d, S> for Accounts<S> {}
impl<'d, S, K: Copy> Book<'d, S> for WaitList<'d, K, Accounts<S>> {}

impl<'d, S> Authority<'d, S> for Accounts<S> {
    fn accounts(&self) -> &Self {
        self
    }

    fn acquire(
        &self,
        index: Position,
        _: &mut Cells<'d>,
        amount: [u32; 2],
    ) -> Result<(), Admission> {
        self.charge::<true>(index, amount)
            .map_err(Admission::Credit)
    }

    fn settle<const REFRESH: bool>(&self, index: Position, _: &mut Cells<'d>, amount: [u32; 2]) {
        Row {
            book: self,
            index,
            state: PhantomData,
        }
        .release(amount);
    }
}

impl<'a, B, S> Row<'a, B, S> {
    pub const fn index(self) -> Index {
        self.index.0
    }

    pub(crate) fn state<'d>(self) -> &'a S
    where
        B: Book<'d, S>,
    {
        &self.book.accounts().balance(self.index).state
    }

    pub fn fits<'d>(self, amount: [u32; 2]) -> bool
    where
        B: Book<'d, S>,
    {
        let accounts = self.book.accounts();
        let reserve = accounts.balance(self.index).reserve;
        (0..2).all(|axis| amount[axis] <= accounts.limit[axis] + reserve[axis])
    }

    pub fn can_charge<'d>(self, amount: [u32; 2]) -> bool
    where
        B: Book<'d, S>,
    {
        self.book
            .accounts()
            .charge::<false>(self.index, amount)
            .is_ok()
    }

    pub(crate) fn try_charge<'d>(
        self,
        gate: &mut Cells<'d>,
        amount: [u32; 2],
    ) -> Result<(), Admission>
    where
        B: Book<'d, S>,
    {
        self.book.acquire(self.index, gate, amount)
    }

    pub(crate) fn refund<'d, const REFRESH: bool>(self, gate: &mut Cells<'d>, amount: [u32; 2])
    where
        B: Book<'d, S>,
    {
        self.book.settle::<REFRESH>(self.index, gate, amount);
    }
}

impl<S> Row<'_, Accounts<S>, S> {
    pub(crate) fn release(self, amount: [u32; 2]) {
        let balance = self.book.balance(self.index);
        balance.release(&self.book.shared, amount);
    }
}

impl<'d, K: Copy, S> Row<'_, WaitList<'d, K, Accounts<S>>, S> {
    pub(crate) fn poll(
        self,
        gate: &mut Cells<'d>,
        amount: Queued,
        key: K,
    ) -> Poll<Result<(), Tickets>>
    where
        K: Eq,
    {
        self.book.poll_entry(self.index, gate, amount, key)
    }

    pub fn cancel(self, gate: &mut region::Token<region::Identity<'d>>) {
        self.book.cancel(self.index, gate);
    }
}
