use std::{
    marker::PhantomData,
    ops::{ControlFlow, Deref, Range},
};

use crate::{
    alloc::{self, array},
    base::{cell::region, num::Step},
    depot::{
        self, Bounds,
        arena::linked::row,
        arena::slab::{
            self, external,
            external::errors,
            sibling::{
                Column, Grant, Key, Pending, Ready, Row, Shared,
                sealed::{Columns, Granted, Queued, Selected},
            },
        },
        queue::{links, pool::fair::credit},
    },
};

type Current<'a, T, G, Tag, const N: usize, C> = Ready<'a, external::Exclusive<T, G, Tag, N>, C>;

pub struct Table<S, C = ()> {
    pub(super) storage: S,
    pub(super) columns: C,
}

impl<S, C> Deref for Table<S, C> {
    type Target = S;

    fn deref(&self) -> &S {
        &self.storage
    }
}

impl<S> Table<S> {
    pub fn new(storage: S) -> Self {
        Self {
            storage,
            columns: (),
        }
    }
}

impl<T, G: Step, Tag, const N: usize> Table<external::Exclusive<T, G, Tag, N>> {
    pub fn try_pair<C: Column>(
        self,
        mut columns: C,
    ) -> Result<Table<external::Exclusive<T, G, Tag, N>, C>, Bounds> {
        columns.check(self.storage.capacity().get())?;
        Ok(Table {
            storage: self.storage,
            columns,
        })
    }
}

type Accounts = credit::Accounts<row::Ends>;
type Token<'d> = region::Token<region::Identity<'d>>;
type Lanes<'d, T, K, L, B, C, S> = Table<row::Slab<'d, T, K, L, B, C>, Box<[S]>>;
type Waiting<'d, T, K, L, W, C, S> = Lanes<'d, T, K, L, credit::WaitList<'d, W, Accounts>, C, S>;
type Local<'a, 'd, T, K, L, B, C, S> = (&'a S, row::Lane<'a, 'd, T, K, L, B, C>);

pub struct States<S> {
    storage: Accounts,
    columns: Box<[S]>,
}

impl<S> States<S> {
    pub fn try_states(
        storage: Accounts,
        mut values: impl Iterator<Item = S>,
    ) -> Result<Self, alloc::Error>
    where
        S: Default,
    {
        let mut fill = array::raw::Fill::new(array::raw::Block::try_new(storage.width(), ())?);
        let columns = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => vacant.insert(values.next().unwrap_or_default()),
                ControlFlow::Break(block) => break block.into_boxed(),
            };
        };
        Ok(Self { storage, columns })
    }

    pub fn try_slab<'d, T, K: Copy, L: Copy, C>(
        self,
        token: &Token<'d>,
        len: u32,
        context: C,
    ) -> Result<Lanes<'d, T, K, L, Accounts, C, S>, alloc::Error> {
        Ok(Table {
            storage: row::Slab::try_new(token, len, self.storage, context)?,
            columns: self.columns,
        })
    }
}

impl<'d, T, K: Copy, L: Copy, C, S> Lanes<'d, T, K, L, Accounts, C, S> {
    pub fn try_bind<W: Copy>(
        self,
        token: &Token<'d>,
    ) -> Result<Waiting<'d, T, K, L, W, C, S>, credit::Setup> {
        Ok(Table {
            storage: self.storage.try_bind(token)?,
            columns: self.columns,
        })
    }
}

impl<'d, T, K: Copy, L: Copy, B: credit::Book<'d, row::Ends>, C, S> Lanes<'d, T, K, L, B, C, S> {
    pub fn get(&self, index: usize) -> Option<Local<'_, 'd, T, K, L, B, C, S>> {
        let lane = self.storage.lane(index)?;
        Some((unsafe { self.columns.get_unchecked(index) }, lane))
    }
}

impl<'d, P, const MAX: u32, T, K, L: Copy, B, C, S>
    Shared<'d, P, MAX, Table<row::Slab<'d, T, K, L, B, C>, Box<[S]>>>
{
    pub fn lane(&self, key: Key<'d, P, MAX>) -> row::Lane<'_, 'd, T, K, L, B, C> {
        row::Lane::from(unsafe { depot::raw::Proof::physical(&self.column.storage, key.link()) })
    }
}

impl<T, G: Step, Tag, const N: usize, C> Table<external::Exclusive<T, G, Tag, N>, C> {
    fn ready(&mut self, index: links::Index) -> Result<Current<'_, T, G, Tag, N, C>, &mut Self> {
        let slot = unsafe { self.storage.core.header(index.raw()) };
        if slot.metadata.state.get() != slab::State::Occupied {
            return Err(self);
        }
        Ok(Ready { owner: self, index })
    }

    pub fn columns(&self) -> &C {
        &self.columns
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.storage.iter_mut()
    }

    pub fn try_occupied(
        &mut self,
        key: external::Key<G, Tag>,
    ) -> Result<Selected<'_, T, G, Tag, N, C>, errors::Lookup<G, Tag>> {
        let entry = self.storage.try_occupied(key)?;
        Ok((
            entry,
            Row {
                column: &mut self.columns,
                index: key.index(),
            },
        ))
    }

    pub fn occupied_at(&mut self, index: u32) -> Result<Selected<'_, T, G, Tag, N, C>, &mut Self> {
        let Ok(position) = slab::raw::Position::try_at(&self.storage.core, index) else {
            return Err(self);
        };
        Ok(Ready {
            index: position.index(),
            owner: self,
        }
        .into_row())
    }

    pub fn try_grant(&mut self) -> Result<Granted<'_, T, G, Tag, N, C>, slab::Vacancy> {
        Ok(Grant {
            entry: self.storage.try_grant()?,
            columns: &mut self.columns,
        })
    }

    pub fn try_grant_in(
        &mut self,
        range: Range<u32>,
    ) -> Result<Granted<'_, T, G, Tag, N, C>, slab::Vacancy> {
        Ok(Grant {
            entry: self.storage.try_grant_in(range)?,
            columns: &mut self.columns,
        })
    }

    pub fn try_except(
        &mut self,
        range: Range<u32>,
        excluded: u32,
    ) -> Result<Granted<'_, T, G, Tag, N, C>, slab::Vacancy> {
        Ok(Grant {
            entry: self.storage.try_except(range, excluded)?,
            columns: &mut self.columns,
        })
    }
}

impl<T, G: Step, Tag, const N: usize, I: depot::raw::Compact, C>
    Table<external::Exclusive<T, G, Tag, N>, Columns<I, C>>
{
    pub fn pop(&mut self) -> Option<Queued<'_, T, G, Tag, N, I, C>> {
        let (index, ()) = self.columns.0.pop_head()?;
        self.ready(index).ok()
    }
}

type Paired<'d, P, const MAX: u32, F, C> = (F, (Shared<'d, P, MAX>, C));
type Located<'a, 'd, P, const MAX: u32, T, G, Tag, const N: usize, F, C> =
    Selected<'a, T, G, Tag, N, Paired<'d, P, MAX, F, C>>;
type Bound<'d, P, const MAX: u32, S, F, T, D, C> = (
    Table<S, Paired<'d, P, MAX, F, C>>,
    Shared<'d, P, MAX, Pending<T, MAX>>,
    Shared<'d, P, MAX, D>,
);

impl<S, F, T, const MAX: u32, D, C> Table<S, (F, (Pending<T, MAX>, (D, C)))> {
    pub fn bind<'d, P, M>(self, _: region::Seed<'d, P, M>) -> Bound<'d, P, MAX, S, F, T, D, C> {
        let (first, (pending, (detached, rest))) = self.columns;
        let brand = PhantomData;
        (
            Table {
                storage: self.storage,
                columns: (first, (Shared { column: (), brand }, rest)),
            },
            Shared {
                column: pending,
                brand,
            },
            Shared {
                column: detached,
                brand,
            },
        )
    }
}

impl<'d, P, const MAX: u32, T, G: Step, Tag, const N: usize, F, C>
    Table<external::Exclusive<T, G, Tag, N>, Paired<'d, P, MAX, F, C>>
{
    pub fn select(
        &mut self,
        key: Key<'d, P, MAX>,
    ) -> Result<Located<'_, 'd, P, MAX, T, G, Tag, N, F, C>, &mut Self> {
        Ok(self.ready(key.link())?.into_row())
    }
}
