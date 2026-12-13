use crate::depot::arena::slab::sibling::{
    Table,
    sealed::{Columns, Selected},
};
use crate::{
    alloc::tail,
    base::num::Step,
    depot::{
        self,
        arena::linked::row,
        arena::slab::{entries, external},
        index::Initialized,
        queue::{
            indexed::{exact, fifo},
            links, pool,
        },
    },
    mem,
};

pub struct Row<'a, C> {
    pub(super) column: &'a mut C,
    pub(super) index: u32,
}

pub struct Grant<'a, E, C> {
    pub(super) entry: E,
    pub(super) columns: &'a mut C,
}

pub struct Ready<'a, S, C> {
    pub(super) owner: &'a mut Table<S, C>,
    pub(super) index: links::Index,
}

impl<'a, T, G: Step, Tag, const N: usize, C> Grant<'a, external::Grant<'a, T, G, Tag, N>, C> {
    pub fn reserve(
        self,
    ) -> (
        external::Vacant<'a, T, G, Tag, entries::Exclusive<true>, N>,
        Row<'a, C>,
    ) {
        let entry = self.entry.reserve();
        let index = entry.index().raw();
        (
            entry,
            Row {
                column: self.columns,
                index,
            },
        )
    }
}

impl<'a, T, G: Step, Tag, const N: usize, C> Ready<'a, external::Exclusive<T, G, Tag, N>, C> {
    pub fn get_mut(&mut self) -> &mut T {
        Ready {
            owner: self.owner,
            index: self.index,
        }
        .into_row()
        .0
        .into_mut()
    }

    pub fn into_row(self) -> Selected<'a, T, G, Tag, N, C> {
        let live = unsafe {
            depot::raw::Proof::<_, Initialized<()>>::initialized((
                &mut self.owner.storage,
                self.index,
            ))
        };
        (
            depot::raw::Project::project(live),
            Row {
                column: &mut self.owner.columns,
                index: self.index.raw(),
            },
        )
    }
}

impl<'a, S, I: depot::raw::Compact, C> Ready<'a, S, Columns<I, C>> {
    pub fn finish(self, retry: bool) -> &'a mut Table<S, Columns<I, C>> {
        if retry {
            Row {
                column: &mut self.owner.columns.0,
                index: self.index.raw(),
            }
            .entry()
            .schedule::<true>(());
        }
        self.owner
    }
}

impl<'a, A, B> Row<'a, (A, B)> {
    pub fn split(self) -> (Row<'a, A>, Row<'a, B>) {
        (
            Row {
                column: &mut self.column.0,
                index: self.index,
            },
            Row {
                column: &mut self.column.1,
                index: self.index,
            },
        )
    }
}

impl<'a> Row<'a, ()> {
    pub fn unit(self) -> &'a mut () {
        self.column
    }
}

impl<'a, T> Row<'a, Box<[T]>> {
    pub fn slot(self) -> &'a mut T {
        unsafe { self.column.get_unchecked_mut(self.index as usize) }
    }
}

impl<'a, 'd, T, K, L: Copy, B, C, S> Row<'a, Table<row::Slab<'d, T, K, L, B, C>, Box<[S]>>> {
    pub fn split(self) -> (&'a mut S, row::Lane<'a, 'd, T, K, L, B, C>) {
        let state = Row {
            column: &mut self.column.columns,
            index: self.index,
        };
        let lane = unsafe {
            depot::raw::Proof::physical(&self.column.storage, links::Index::new_raw(self.index))
        };
        (state.slot(), row::Lane::from(lane))
    }
}

impl<'a, T, S, const TRACK: bool> Row<'a, pool::Lanes<T, S, TRACK>> {
    pub fn lane(self) -> pool::Lane<'a, T, S, TRACK> {
        depot::raw::Project::project(unsafe {
            depot::raw::Proof::initialized((self.column, self.index as usize))
        })
    }
}

impl<I: depot::raw::Compact> Row<'_, fifo::List<(), I>> {
    pub fn entry(&mut self) -> exact::Entry<'_, (), I> {
        let key = unsafe { I::from_raw(self.index) };
        depot::raw::Project::project(unsafe {
            depot::raw::Proof::initialized((&mut *self.column, key))
        })
    }
}

impl<'a, 'd, H: 'd, T: 'd, R> Row<'a, mem::Lease<R>>
where
    R: mem::Return<Item = tail::raw::Portion<'d, H, T>>,
{
    pub fn lease(self) -> depot::raw::Proof<(&'a mem::Lease<R>, usize), Initialized<()>> {
        unsafe { depot::raw::Proof::initialized((&*self.column, self.index as usize)) }
    }
}
