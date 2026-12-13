use std::mem::MaybeUninit;

use crate::{
    depot::{
        self,
        arena::linked::row::sealed::{Cells, Ends, Index, Lane, Node, Rows, Token, places::One},
        queue::pool::fair::credit::Book,
    },
    mem::{self, sealed::initialized, slot},
};

pub struct Cursor<'t, 'd, T, K, L: Copy> {
    rows: &'t Rows<'d, T, K, L>,
    index: Index,
}

pub(super) struct Position<'s, 'd, T, K, L: Copy, B, C> {
    lane: Lane<'s, 'd, T, K, L, B, C>,
    links: &'s Ends,
    index: Index,
}

pub struct Published<'s, 't, 'd, T, K, L: Copy, B, C> {
    pub(super) row: Position<'s, 'd, T, K, L, B, C>,
    pub(super) token: &'t mut Token<'d>,
}

pub struct Acks<'s, 't, 'd, T, K, L: Copy, B, C> {
    pub(super) head: Option<Position<'s, 'd, T, K, L, B, C>>,
    pub(super) token: &'t mut Token<'d>,
}

pub struct Ack<'s, 'a, 'd, T, K, L: Copy, B, C> {
    head: slot::Occupied<'a, Position<'s, 'd, T, K, L, B, C>, (), slot::Tagged>,
    token: &'a mut Token<'d>,
}

impl<'t, 'd, T, K: Copy, L: Copy> Cursor<'t, 'd, T, K, L> {
    pub(super) fn at(rows: &'t Rows<'d, T, K, L>, index: Option<Index>) -> Option<Self> {
        Some(Self {
            rows,
            index: index?,
        })
    }

    pub fn split(self) -> (&'t T, L, L, Option<Self>) {
        let node = unsafe { &*self.rows.ptr(self.index) };
        let body = unsafe { &node.value.assume_init_ref().0 };
        let wire = unsafe { node.wire.assume_init() };
        let left = unsafe { *initialized(&node.left) };
        (body, wire, left, Self::at(self.rows, node.next))
    }
}

impl<'s, 'd, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> Position<'s, 'd, T, K, L, B, C> {
    pub(super) fn new(lane: Lane<'s, 'd, T, K, L, B, C>) -> Option<Self> {
        let links = lane.account().state();
        Some(Self {
            lane,
            links,
            index: links.0.head()?,
        })
    }

    fn node(&self) -> &Node<T, K, L> {
        unsafe { &*self.lane.slab.rows.ptr(self.index) }
    }

    fn retire<'t>(&self, token: &'t mut Token<'d>) -> (Option<Index>, slot::Occupied<'t, (T, K)>)
    where
        's: 't,
    {
        let (next, body) = self.lane.release(token, self.index);
        unsafe { depot::raw::EndsPop::advance(&self.links.0, next) };
        (next, body)
    }
}

impl<'s: 't, 't, 'd, T, K: Copy, L: Copy, B: Book<'d, Ends>, C>
    Published<'s, 't, 'd, T, K, L, B, C>
{
    pub fn tag(&self) -> K {
        unsafe { self.row.node().value.assume_init_ref().1 }
    }

    pub fn geometry(&self) -> (L, u32) {
        let node = self.row.node();
        unsafe { (node.wire.assume_init(), node.resident.assume_init()) }
    }

    pub fn cells(&mut self) -> &mut Cells<'d> {
        Cells::from_token(self.token)
    }

    pub fn pop(self) -> slot::Occupied<'t, (T, K)> {
        self.row.retire(self.token).1
    }

    pub fn discard(mut self) -> Option<Self> {
        self.row.index = self.row.retire(self.token).0?;
        Some(self)
    }

    pub fn transfer<D: Book<'d, Ends>, M>(self, dest: One<'_, 'd, T, MaybeUninit<()>, L, D, M>) {
        let wire = self.geometry().0;
        let body = self.row.retire(self.token).1.split().0.into_inner();
        dest.commit(self.token, body, MaybeUninit::new(()), wire);
    }
}

impl<'s: 't, 't, 'd, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> Acks<'s, 't, 'd, T, K, L, B, C> {
    pub fn head(&mut self) -> Option<Ack<'s, '_, 'd, T, K, L, B, C>> {
        Some(Ack {
            head: mem::raw::Storage::select(&mut self.head).break_value()?,
            token: self.token,
        })
    }
}

impl<'s: 'a, 'a, 'd, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> Ack<'s, 'a, 'd, T, K, L, B, C> {
    pub fn left(&self) -> L {
        unsafe { *initialized(&self.head.get().node().left) }
    }

    pub fn shrink(self, left: L) {
        let row = self.head.get();
        let rows = &row.lane.slab.rows;
        rows.cell(Cells::from_token(self.token), row.index).left = Some(left);
    }

    pub fn pop(mut self) -> slot::Occupied<'a, (T, K)> {
        let (next, body) = self.head.get().retire(self.token);
        if let Some(index) = next {
            self.head.get_mut().index = index;
        } else {
            self.head.clear();
        }
        body
    }
}
