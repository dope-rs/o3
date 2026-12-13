use std::{cell::Cell, marker::PhantomData, mem::MaybeUninit, num::NonZero, ops};

use crate::{
    alloc::{self, array},
    base::{cell::region, num::bounded},
    depot::{arena::slab::sibling::Key, queue::links::Index},
};

#[derive(Debug, Default)]
pub struct Row<T, A = ()> {
    value: T,
    aux: A,
    next: Cell<Option<Index>>,
}

#[derive(Debug)]
pub struct Store<T, A = (), K = ()> {
    rows: array::raw::Block<Row<T, A>, usize>,
    head: Option<Index>,
    tail: Option<Index>,
    brand: PhantomData<K>,
}

type Storage<T, A> = array::raw::Block<MaybeUninit<Row<T, A>>, usize>;
type Step<T, A, K> = ops::ControlFlow<Store<T, A, K>, Fill<T, A, K, array::raw::Vacant>>;

pub struct Fill<T, A, K, P = ()>(array::raw::Fill<Storage<T, A>, P>, PhantomData<K>);

pub enum Front {}
pub enum Detached {}

pub struct Entry<'a, T, A, P = (), K = ()> {
    owner: &'a mut Store<T, A, K>,
    index: Index,
    phase: PhantomData<P>,
}

impl<T, A> Row<T, A> {
    pub fn get(&self) -> &T {
        &self.value
    }

    pub fn aux(&self) -> &A {
        &self.aux
    }
}

impl<T, A> Store<T, A> {
    pub fn try_new(count: NonZero<u32>) -> Result<Self, alloc::Error>
    where
        T: Default,
        A: Default,
    {
        Ok(Self::new(
            Storage::try_new(count.get() as usize, ())?.defaults(),
        ))
    }

    pub fn try_fill<'d, P, N, const MAX: u32>(
        count: bounded::raw::NonZeroU32<1, MAX>,
        _: region::Seed<'d, P, N>,
    ) -> Result<Fill<T, A, Key<'d, P, MAX>>, alloc::Error> {
        let rows = Storage::try_new(count.into_usize(), ())?;
        Ok(Fill(array::raw::Fill::new(rows), PhantomData))
    }
}

impl<T, A, K> Store<T, A, K> {
    fn new(rows: array::raw::Block<Row<T, A>, usize>) -> Self {
        Self {
            rows,
            head: None,
            tail: None,
            brand: PhantomData,
        }
    }

    pub fn capacity(&self) -> usize {
        *self.rows.extent()
    }

    pub fn is_empty(&self) -> bool {
        self.head.is_none()
    }

    pub fn get(&self, index: u32) -> Option<&T> {
        self.rows.get(index as usize).map(Row::get)
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.rows.iter().map(Row::get)
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.rows.iter_mut().map(|row| &mut row.value)
    }

    pub fn into_storage(self) -> Box<[Row<T, A>]> {
        self.rows.into_boxed()
    }

    pub fn entry(&mut self, index: u32) -> Option<Entry<'_, T, A, (), K>> {
        let index = Index::within(index as usize, self.capacity() as u32)?;
        Some(self.select(index))
    }

    pub fn first(&mut self) -> Entry<'_, T, A, (), K> {
        self.select(Index::ZERO)
    }

    pub fn front(&mut self) -> Option<Entry<'_, T, A, Front, K>> {
        let head = self.head?;
        Some(self.select(head))
    }

    fn select<P>(&mut self, index: Index) -> Entry<'_, T, A, P, K> {
        Entry {
            owner: self,
            index,
            phase: PhantomData,
        }
    }

    fn row(&self, index: Index) -> &Row<T, A> {
        unsafe { &*self.rows.as_ptr().add(index.get()) }
    }
}

impl<'d, T, A, P, const MAX: u32> Store<T, A, Key<'d, P, MAX>> {
    pub fn resolve(&self, key: Key<'d, P, MAX>) -> &T {
        self.row(key.link()).get()
    }
}

impl<T, A, K> Fill<T, A, K> {
    pub fn next(self) -> Step<T, A, K> {
        match self.0.next() {
            ops::ControlFlow::Continue(place) => ops::ControlFlow::Continue(Fill(place, self.1)),
            ops::ControlFlow::Break(rows) => ops::ControlFlow::Break(Store::new(rows)),
        }
    }
}

impl<'d, T, A, P, const MAX: u32> Fill<T, A, Key<'d, P, MAX>, array::raw::Vacant> {
    pub fn position(&self) -> bounded::raw::NonZeroU32<1, MAX> {
        let index = unsafe { Index::new_usize(self.0.index()) };
        unsafe { bounded::raw::NonZeroU32::from_proven(index.position()) }
    }
}

impl<T, A, K> Fill<T, A, K, array::raw::Vacant> {
    pub fn insert(self, value: T, aux: A) -> Fill<T, A, K> {
        let row = Row {
            value,
            aux,
            next: Cell::new(None),
        };
        Fill(self.0.insert(row), self.1)
    }
}

impl<'d, T, A, P, F, const MAX: u32> Entry<'_, T, A, F, Key<'d, P, MAX>> {
    pub fn key(&self) -> Key<'d, P, MAX> {
        unsafe { Key::new(self.index) }
    }
}

impl<T, A, P, K> ops::Deref for Entry<'_, T, A, P, K> {
    type Target = Row<T, A>;

    fn deref(&self) -> &Self::Target {
        self.owner.row(self.index)
    }
}

impl<'a, T, A, P, K> Entry<'a, T, A, P, K> {
    pub fn index(&self) -> u32 {
        self.index.raw()
    }

    pub fn get_mut(&mut self) -> &mut T {
        unsafe { &mut (*self.owner.rows.as_mut_ptr().add(self.index.get())).value }
    }

    pub fn into_row(self) -> &'a Row<T, A> {
        self.owner.row(self.index)
    }
}

impl<T, A, K> Entry<'_, T, A, (), K> {
    pub fn mark(self) {
        if self.next.get().is_none() {
            self.owner.select::<Detached>(self.index).push();
        }
    }
}

impl<'a, T, A, K> Entry<'a, T, A, Front, K> {
    pub fn pop(self) -> Entry<'a, T, A, Detached, K> {
        let next = self.next.take();
        self.owner.head = if next == Some(self.index) {
            self.owner.tail = None;
            None
        } else {
            next
        };
        self.owner.select(self.index)
    }
}

impl<T, A, K> Entry<'_, T, A, Detached, K> {
    pub fn push(self) {
        self.next.set(Some(self.index));
        if let Some(tail) = self.owner.tail.replace(self.index) {
            self.owner.row(tail).next.set(Some(self.index));
        } else {
            self.owner.head = Some(self.index);
        }
    }
}
