use crate::depot::arena::linked::row::sealed::{
    Cells, Index, Ready, Rows, Token,
    cursor::{Acks, Cursor, Position, Published},
    draft::Draft,
    front::Front,
    pairs::{Charge, Pair},
    places::One,
};
use crate::{
    alloc,
    base::num::bounded,
    depot::{
        self,
        arena::linked::fifo::ends,
        capacity,
        queue::{
            links,
            pool::fair::credit::{self, Book, RawBook},
        },
    },
    mem::slot,
};
use std::task::{Poll, ready};

pub struct Ends(pub(super) ends::Cell<Option<Index>>);

impl Default for Ends {
    fn default() -> Self {
        Self(ends::Cell::empty())
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Admission {
    Storage,
    Credit(credit::Admission),
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Failure {
    Storage(u32),
    Tickets(credit::Tickets),
}

pub trait Reservation<'d> {
    type Single;

    fn prefix(self, token: &mut Token<'d>) -> Self::Single;
    fn rollback(self, token: &mut Token<'d>);
}

pub struct Slab<'d, T, K, L: Copy, B, C> {
    pub(super) rows: Rows<'d, T, K, L>,
    book: B,
    context: C,
}

pub struct Lane<'s, 'd, T, K, L: Copy, B, C> {
    pub(super) slab: &'s Slab<'d, T, K, L, B, C>,
    pub(super) index: Index,
}

impl<T, K, L: Copy, B, C> Copy for Lane<'_, '_, T, K, L, B, C> {}

type Physical<'s, S> = depot::raw::Proof<(&'s S, links::Index), capacity::Physical>;

impl<'s, 'd, T, K, L: Copy, B, C> From<Physical<'s, Slab<'d, T, K, L, B, C>>>
    for Lane<'s, 'd, T, K, L, B, C>
{
    fn from(source: Physical<'s, Slab<'d, T, K, L, B, C>>) -> Self {
        let (slab, index) = source.into_inner();
        Self {
            slab,
            index: index.position(),
        }
    }
}
impl<T, K, L: Copy, B, C> Clone for Lane<'_, '_, T, K, L, B, C> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<'d, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> Slab<'d, T, K, L, B, C> {
    pub fn try_new(token: &Token<'d>, len: u32, book: B, context: C) -> Result<Self, alloc::Error> {
        Ok(Self {
            rows: Rows::try_new(token, len)?,
            book,
            context,
        })
    }
    pub fn book(&self) -> &B {
        &self.book
    }
    pub fn lane(&self, index: usize) -> Option<Lane<'_, 'd, T, K, L, B, C>> {
        Some(Lane {
            slab: self,
            index: self.book.lane(index)?.index(),
        })
    }
}

type Bound<'d, T, K, L, W, C> = Slab<'d, T, K, L, Ready<'d, W>, C>;

impl<'d, T, K: Copy, L: Copy, C> Slab<'d, T, K, L, credit::Accounts<Ends>, C> {
    pub fn try_bind<W: Copy>(
        self,
        token: &Token<'d>,
    ) -> Result<Bound<'d, T, K, L, W, C>, credit::Setup> {
        Ok(Slab {
            rows: self.rows,
            book: credit::WaitList::try_bind(token, self.book)?,
            context: self.context,
        })
    }
}

impl<'s, 'd, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> Lane<'s, 'd, T, K, L, B, C> {
    pub fn account(self) -> credit::Row<'s, B, Ends> {
        unsafe { self.slab.book.lane_at(self.index) }
    }
    pub fn index(self) -> Index {
        self.index
    }
    pub fn context(self) -> &'s C {
        &self.slab.context
    }
    pub fn is_empty(self) -> bool {
        self.account().state().0.is_empty()
    }

    pub fn cursor<'t>(self, _: &'t Token<'d>) -> Option<Cursor<'t, 'd, T, K, L>>
    where
        's: 't,
    {
        Cursor::at(&self.slab.rows, self.account().state().0.head())
    }

    pub fn front<'t>(self, token: &'t mut Token<'d>) -> Option<Published<'s, 't, 'd, T, K, L, B, C>>
    where
        's: 't,
    {
        Some(Published {
            row: Position::new(self)?,
            token,
        })
    }

    pub(super) fn release<'t>(
        self,
        token: &'t mut Token<'d>,
        index: Index,
    ) -> (Option<Index>, slot::Occupied<'t, (T, K)>)
    where
        's: 't,
    {
        let cells = Cells::from_token(token);
        let rows = &self.slab.rows;
        let node = rows.cell(cells, index);
        let (next, resident) = node.retire();
        rows.recycle(node, index);
        let value = node.value.as_mut_ptr();
        self.account().refund::<true>(cells, [1, resident]);
        (next, unsafe { slot::raw::Guard::occupied(value) })
    }

    pub fn try_one(
        self,
        token: &mut Token<'d>,
        resident: u32,
    ) -> Result<One<'s, 'd, T, K, L, B, C>, Admission> {
        let index = self.slab.rows.free.get().ok_or(Admission::Storage)?;
        let cells = Cells::from_token(token);
        self.account()
            .try_charge(cells, [1, resident])
            .map_err(Admission::Credit)?;
        self.slab.rows.take(cells, index);
        Ok(One {
            lane: self,
            index,
            resident,
        })
    }

    pub fn try_draft<'t>(
        self,
        token: &'t mut Token<'d>,
        amount: [u32; 2],
    ) -> Result<Draft<'s, 't, 'd, T, K, L, B, C>, credit::Admission> {
        let cells = Cells::from_token(token);
        self.account().try_charge(cells, amount)?;
        Ok(Draft {
            lane: self,
            cells,
            links: Ends::default(),
            remaining: amount,
        })
    }
}

impl<'s, 'd, T, L: Copy, C> Lane<'s, 'd, T, (), L, credit::Accounts<Ends>, C> {
    pub fn take_front<'t>(self, token: &'t mut Token<'d>) -> Option<Front<'s, 't, 'd, T, L>>
    where
        's: 't,
    {
        let account = self.account();
        let head = account.state().0.front()?;
        let rows = &self.slab.rows;
        let index = head.get();
        let node = rows.cell(Cells::from_token(token), index);
        node.left = None;
        let _ = ends::Front::advance(unsafe { depot::raw::Proof::detach(head, node.next) });
        Some(Front {
            rows,
            account,
            index,
            node,
        })
    }
}

type Grant<T> = Poll<Result<T, Failure>>;
type Single<'s, 'd, T, K, L, W, C> = Grant<One<'s, 'd, T, K, L, Ready<'d, W>, C>>;
type Double<'s, 'd, T, K, L, W, C> = Grant<Pair<'s, 'd, T, K, L, Ready<'d, W>, C>>;

impl<'s, 'd, T, K: Copy, L: Copy, W: Copy + Eq, C> Lane<'s, 'd, T, K, L, Ready<'d, W>, C> {
    pub fn acks<'t>(self, token: &'t mut Token<'d>) -> Acks<'s, 't, 'd, T, K, L, Ready<'d, W>, C>
    where
        's: 't,
    {
        Acks {
            head: Position::new(self),
            token,
        }
    }

    fn poll<const N: u32>(self, cells: &mut Cells<'d>, resident: u32, key: W) -> Grant<Index> {
        let request = credit::Queued::new(bounded::raw::U32::exact::<N>(), resident);
        let account = self.account();
        ready!(account.poll(cells, request, key)).map_err(Failure::Tickets)?;
        Poll::Ready(self.slab.rows.free.get().ok_or_else(|| {
            account.refund::<true>(cells, [N, resident]);
            Failure::Storage(0)
        }))
    }

    pub fn poll_one(
        self,
        cells: &mut Cells<'d>,
        resident: u32,
        key: W,
    ) -> Single<'s, 'd, T, K, L, W, C> {
        let index = ready!(self.poll::<1>(cells, resident, key))?;
        self.slab.rows.take(cells, index);
        Poll::Ready(Ok(One {
            lane: self,
            index,
            resident,
        }))
    }

    pub fn poll_pair<const PREFIX: usize>(
        self,
        cells: &mut Cells<'d>,
        charge: Charge<PREFIX>,
        key: W,
    ) -> Double<'s, 'd, T, K, L, W, C> {
        let total = charge.total().get();
        let first = ready!(self.poll::<2>(cells, total, key))?;
        let rows = &self.slab.rows;
        let Some(last) = rows.cell(cells, first).next else {
            self.account().refund::<true>(cells, [2, total]);
            return Poll::Ready(Err(Failure::Storage(1)));
        };
        rows.take(cells, last);
        Poll::Ready(Ok(Pair::new(self, first, last, charge)))
    }
}
