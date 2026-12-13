use std::mem::MaybeUninit;

use crate::{
    depot::{
        arena::linked::row::sealed::{Cells, Ends, Index, Lane, Node, Token, owners::Reservation},
        queue::pool::fair::{self, credit::Book},
    },
    mem::{self, slot},
};

pub struct One<'s, 'd, T, K, L: Copy, B, C> {
    pub(super) lane: Lane<'s, 'd, T, K, L, B, C>,
    pub(super) index: Index,
    pub(super) resident: u32,
}

pub struct Reduced<O> {
    pub(super) owner: O,
    pub(super) actual: u32,
}

pub struct Filled<'s, 'd, T, K, L: Copy, B, C> {
    lane: Lane<'s, 'd, T, K, L, B, C>,
    index: Index,
}

pub struct Posted<'s, 't, 'd, T, K, L: Copy, B, C> {
    filled: Filled<'s, 'd, T, K, L, B, C>,
    token: &'t mut Token<'d>,
}

type Transfer<'a, 's, 'd, V, W, T, L, B, C> = (
    fair::raw::Permit<'a, 'd, V, W>,
    Filled<'s, 'd, T, MaybeUninit<()>, L, B, C>,
);

impl<'d, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> Reservation<'d> for One<'_, 'd, T, K, L, B, C> {
    type Single = Self;

    fn prefix(self, _: &mut Token<'d>) -> Self {
        self
    }

    fn rollback(self, token: &mut Token<'d>) {
        let cells = Cells::from_token(token);
        let rows = &self.lane.slab.rows;
        rows.recycle(rows.cell(cells, self.index), self.index);
        self.lane
            .account()
            .refund::<true>(cells, [1, self.resident]);
    }
}

impl<'s, 'd, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> One<'s, 'd, T, K, L, B, C> {
    pub fn commit(self, token: &mut Token<'d>, body: T, tag: K, wire: L) {
        self.fill(Cells::from_token(token), (body, tag), wire)
            .append(token);
    }

    pub fn try_admit(self, actual: usize) -> Result<Reduced<Self>, Self> {
        Reduced::try_new(self.resident, self, actual)
    }

    fn fill(self, cells: &mut Cells<'d>, value: (T, K), wire: L) -> Filled<'s, 'd, T, K, L, B, C> {
        let node = self.lane.slab.rows.cell(cells, self.index);
        node.value.write(value);
        self.ready(node, wire)
    }

    pub(super) fn ready(self, node: &mut Node<T, K, L>, wire: L) -> Filled<'s, 'd, T, K, L, B, C> {
        node.publish(wire, self.resident);
        Filled {
            lane: self.lane,
            index: self.index,
        }
    }

    pub fn post<'t>(
        self,
        token: &'t mut Token<'d>,
        body: T,
        tag: K,
        wire: L,
    ) -> Posted<'s, 't, 'd, T, K, L, B, C> {
        Posted {
            filled: self.fill(Cells::from_token(token), (body, tag), wire),
            token,
        }
    }
}

impl<'s, 'd, T, L: Copy, B: Book<'d, Ends>, C> One<'s, 'd, T, MaybeUninit<()>, L, B, C> {
    pub fn fill_from<'a, V: Into<(T, MaybeUninit<()>)>, W>(
        self,
        cells: &mut Cells<'d>,
        head: fair::raw::Front<'_, 'a, 'd, V, W>,
        wire: L,
    ) -> Transfer<'a, 's, 'd, V, W, T, L, B, C> {
        let (value, permit) = head.take();
        (permit, self.fill(cells, value.into(), wire))
    }
}

impl<O> Reduced<O> {
    pub(super) fn try_new(limit: u32, owner: O, actual: usize) -> Result<Self, O> {
        if actual > limit as usize {
            return Err(owner);
        }
        Ok(Self {
            owner,
            actual: actual as u32,
        })
    }
}

impl<'s, 'd, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> Reduced<One<'s, 'd, T, K, L, B, C>> {
    pub(super) fn settle(self, token: &mut Token<'d>) -> One<'s, 'd, T, K, L, B, C> {
        let mut one = self.owner;
        let slack = one.resident - self.actual;
        if slack != 0 {
            one.lane
                .account()
                .refund::<true>(Cells::from_token(token), [0, slack]);
            one.resident = self.actual;
        }
        one
    }

    pub fn commit(self, token: &mut Token<'d>, body: T, tag: K, wire: L) {
        self.settle(token).commit(token, body, tag, wire);
    }
}

impl<'d, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> Filled<'_, 'd, T, K, L, B, C> {
    pub fn append(self, token: &mut Token<'d>) {
        self.lane.slab.rows.append(
            Cells::from_token(token),
            self.lane.account().state(),
            self.index,
            Some(self.index),
        );
    }
}

impl<'s, 't, 'd, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> Posted<'s, 't, 'd, T, K, L, B, C> {
    pub fn token(&mut self) -> &mut Token<'d> {
        self.token
    }

    pub fn parts(&mut self) -> (&T, &mut Token<'d>) {
        let node = self.filled.lane.slab.rows.ptr(self.filled.index);
        (unsafe { &(*node).value.assume_init_ref().0 }, self.token)
    }

    pub fn append(self) {
        self.filled.append(self.token);
    }

    pub fn cancel<'p>(self) -> slot::Occupied<'p, (T, K)>
    where
        's: 'p,
        't: 'p,
    {
        self.filled.lane.release(self.token, self.filled.index).1
    }
}

impl<'d, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> mem::Return
    for Posted<'_, '_, 'd, T, K, L, B, C>
{
    type Item = ();

    fn return_item(self, (): ()) {
        drop(self.cancel());
    }
}
