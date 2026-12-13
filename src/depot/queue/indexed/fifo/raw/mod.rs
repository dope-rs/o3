use std::{cell, iter, mem, num::NonZero, ops::ControlFlow};

use crate::{
    alloc::{self, Blank, array},
    depot::{
        self, Bounds, capacity,
        queue::{indexed::fifo::Lane, links},
    },
};

mod archive;
mod entry;
mod section;
mod source;

pub use archive::Archive;
pub use entry::Entry;
pub(in crate::depot::queue::indexed) use entry::Exclusive;
pub use section::Section;
pub(super) use source::Source;

type Rows<T, S> = array::raw::Block<T, capacity::Count, S>;

struct Node<T, P, const N: usize> {
    state: P,
    values: [cell::Cell<mem::MaybeUninit<T>>; N],
    hooks: [links::Hook; N],
}

/// Fixed storage with an independent payload and link for each plane.
#[repr(transparent)]
pub struct Store<T, P = (), const N: usize = 1, C: depot::raw::ChainCount = u32> {
    block: Rows<Node<T, P, N>, [links::raw::Chain<C>; N]>,
}

pub(super) struct Selected<'a, T, P, const N: usize, C: depot::raw::ChainCount>(
    &'a Store<T, P, N, C>,
    usize,
);

impl<T, P, const N: usize, C: depot::raw::ChainCount> Default for Store<T, P, N, C> {
    fn default() -> Self {
        const { assert!(N > 0) };
        Self {
            block: Rows::empty(Blank::BLANK),
        }
    }
}

impl<T, P, const N: usize, C: depot::raw::ChainCount> Store<T, P, N, C> {
    pub fn try_count(count: capacity::Count) -> Result<Self, alloc::Error>
    where
        P: Blank,
    {
        const { assert!(N > 0) };
        let mut fill = array::raw::Fill::new(Rows::try_new(count, Blank::BLANK)?);
        loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    let index = links::Index::ordinal(vacant.index());
                    vacant.insert(Node {
                        state: P::BLANK,
                        values: Blank::BLANK,
                        hooks: [(); N].map(|()| links::Hook::new(index)),
                    })
                }
                ControlFlow::Break(block) => return Ok(Self { block }),
            };
        }
    }

    pub fn capacity(&self) -> usize {
        self.block.extent().get()
    }

    pub fn get(&self, index: usize) -> Option<Entry<'_, T, P, N, C>> {
        let index = links::Index::within(index, self.block.extent().raw())?;
        Some(Entry { store: self, index })
    }

    pub fn iter(&self) -> impl Iterator<Item = Entry<'_, T, P, N, C>> {
        links::Index::positions(0..self.block.extent().raw())
            .map(move |index| Entry { store: self, index })
    }

    pub fn queue<const Q: usize>(&self) -> Lane<'_, T, P, N, C, Q> {
        const { assert!(Q < N) };
        Lane(self)
    }

    pub(super) fn chain<const Q: usize>(&self) -> &links::raw::Chain<C> {
        const { assert!(Q < N) };
        &self.block.state()[Q]
    }

    pub(super) fn selected<const Q: usize>(
        &self,
    ) -> (&links::raw::Chain<C>, Selected<'_, T, P, N, C>) {
        (self.chain::<Q>(), Selected(self, Q))
    }

    pub fn resident_ptr(&mut self, index: links::Index) -> *mut P {
        let row = self.block.as_mut_ptr().wrapping_add(index.get());
        row.wrapping_byte_add(mem::offset_of!(Node<T, P, N>, state))
            .cast()
    }
}

impl<T: Copy, P: Blank, const N: usize> Store<T, P, N, ()> {
    pub fn try_new(capacity: usize) -> Result<Self, alloc::Error> {
        let count = capacity::Count::try_count(capacity, alloc::Error::Overflow)?;
        Self::try_count(count)
    }
}

impl<T: Copy, P, const N: usize> Store<T, P, N, ()> {
    pub fn try_entry(&self, index: usize) -> Result<Entry<'_, T, P, N, ()>, Bounds> {
        self.get(index).ok_or(Bounds {
            index,
            capacity: self.capacity(),
        })
    }
}

impl<T, R, const N: usize, C: depot::raw::ChainCount> Store<T, mem::MaybeUninit<R>, N, C> {
    /// # Safety
    pub unsafe fn drop_states(&mut self) {
        if mem::needs_drop::<R>() {
            let mut next = self.chain::<0>().first();
            while let Some(index) = next {
                let node = unsafe { self.block.get_unchecked_mut(index.get()) };
                next = node.hooks[0].next_index();
                unsafe { node.state.assume_init_drop() };
            }
        }
    }
}

const _: () = {
    assert!(mem::size_of::<Store<u64, (), 1, ()>>() == 24);
    assert!(mem::size_of::<Store<u64, (), 2, ()>>() == 32);
    assert!(mem::size_of::<Entry<'_, u64, (), 1, ()>>() == 16);
    assert!(mem::size_of::<Option<Entry<'_, u64, (), 1, ()>>>() == 16);
    assert!(mem::size_of::<Entry<'_, u64, (), 2, ()>>() == 16);
    assert!(mem::size_of::<Option<Entry<'_, u64, (), 2, ()>>>() == 16);
};

type Link = NonZero<u32>;

pub(super) fn successor<T, S>(
    slot: &array::raw::Fill<Rows<mem::MaybeUninit<T>, S>, array::raw::Vacant>,
) -> Option<Link> {
    links::Index::within(slot.index() + 1, slot.site().extent().raw()).map(links::Index::position)
}

#[repr(C)]
struct Row<H, D> {
    next: cell::Cell<Option<Link>>,
    header: cell::Cell<H>,
    body: cell::Cell<D>,
}

pub struct Pool<H, D> {
    rows: Rows<Row<H, D>, cell::Cell<Option<Link>>>,
}

struct List<'s, H, D> {
    pool: &'s Pool<H, D>,
    ends: Option<[Link; 2]>,
}

pub struct Chain<'s, H, D, P = ()> {
    list: List<'s, H, D>,
    payload: P,
}

pub struct Cursor<'a, 's, H, D, P = (), S = ()> {
    owner: &'a Chain<'s, H, D, P>,
    next: Option<Link>,
    pub state: S,
}

impl<H, D> Default for Pool<H, D> {
    fn default() -> Self {
        Self {
            rows: Rows::empty(Blank::BLANK),
        }
    }
}

impl<H: Copy, D: Copy> Pool<H, D> {
    pub fn try_new(count: u32, (header, body): (H, D)) -> Result<Self, alloc::Error> {
        if count == 0 {
            return Ok(Self::default());
        }
        let free = cell::Cell::new(Some(Link::MIN));
        let mut fill = array::raw::Fill::new(Rows::try_new(capacity::Count::new(count), free)?);
        loop {
            fill = match fill.next() {
                ControlFlow::Continue(slot) => {
                    let next = successor(&slot);
                    slot.insert(Row {
                        next: cell::Cell::new(next),
                        header: cell::Cell::new(header),
                        body: cell::Cell::new(body),
                    })
                }
                ControlFlow::Break(rows) => return Ok(Self { rows }),
            };
        }
    }
}

impl<H, D> Pool<H, D> {
    pub const ROW_SIZE: usize = mem::size_of::<Row<H, D>>();

    pub fn chain(&self) -> Chain<'_, H, D> {
        Chain {
            list: List {
                pool: self,
                ends: None,
            },
            payload: (),
        }
    }

    fn row(&self, link: Link) -> &Row<H, D> {
        unsafe { self.rows.get_unchecked(link.get() as usize - 1) }
    }
}

impl<H, D> Drop for List<'_, H, D> {
    fn drop(&mut self) {
        if let Some([first, last]) = self.ends {
            let old = self.pool.rows.state().replace(Some(first));
            self.pool.row(last).next.set(old);
        }
    }
}

impl<'s, H: Copy, D: Copy> Chain<'s, H, D> {
    pub fn try_push(&mut self, header: H, body: D) -> Result<(), capacity::Full> {
        let List { pool, ends } = &mut self.list;
        let free = pool.rows.state();
        let link = free.get().ok_or(capacity::Full)?;
        let row = pool.row(link);
        free.set(row.next.replace(None));
        row.header.set(header);
        row.body.set(body);
        match ends {
            Some([_, last]) => pool.row(mem::replace(last, link)).next.set(Some(link)),
            None => *ends = Some([link; 2]),
        }
        Ok(())
    }

    pub fn bind<P>(self, payload: P) -> Chain<'s, H, D, P> {
        Chain {
            list: self.list,
            payload,
        }
    }
}

impl<'s, H, D, P> Chain<'s, H, D, P> {
    fn head(&self) -> Option<Link> {
        Some(self.list.ends?[0])
    }

    fn section<'a, M>(&'a self, marks: &'a M) -> Section<'a, 's, H, D, P, M> {
        Section { chain: self, marks }
    }

    pub fn payload(&self) -> &P {
        &self.payload
    }

    pub fn into_parts(self) -> (Chain<'s, H, D>, P) {
        (
            Chain {
                list: self.list,
                payload: (),
            },
            self.payload,
        )
    }

    pub fn cursor(&self) -> Cursor<'_, 's, H, D, P> {
        Cursor {
            owner: self,
            next: self.head(),
            state: (),
        }
    }
}

impl<H, D, P, S: Copy> Clone for Cursor<'_, '_, H, D, P, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<H, D, P, S: Copy> Copy for Cursor<'_, '_, H, D, P, S> {}

impl<'a, 's, H, D, P, S> Cursor<'a, 's, H, D, P, S> {
    pub fn with_state<T>(self, state: T) -> Cursor<'a, 's, H, D, P, T> {
        Cursor {
            owner: self.owner,
            next: self.next,
            state,
        }
    }

    pub fn payload(&self) -> &'a P {
        self.owner.payload()
    }

    pub fn walk(&mut self) -> Walk<'a, (), &mut Self> {
        Walk {
            cursor: self,
            marks: &(),
        }
    }

    pub fn shift(&mut self) -> Option<(H, &'a cell::Cell<D>)>
    where
        H: Copy,
    {
        let row = self.owner.list.pool.row(self.next?);
        self.next = row.next.get();
        Some((row.header.get(), &row.body))
    }
}

impl<H: Copy, D: Copy, P, S> Iterator for Cursor<'_, '_, H, D, P, S> {
    type Item = (H, D);

    fn next(&mut self) -> Option<Self::Item> {
        let (header, body) = self.shift()?;
        Some((header, body.get()))
    }
}

impl<H: Copy, D: Copy, P, S> iter::FusedIterator for Cursor<'_, '_, H, D, P, S> {}

const _: () = {
    assert!(mem::size_of::<Option<Link>>() == 4);
    assert!(mem::size_of::<Option<[Link; 2]>>() == 8);
    assert!(mem::size_of::<Row<u8, u64>>() == 16);
    assert!(mem::size_of::<Chain<'_, u8, u64>>() == 16);
    assert!(mem::size_of::<Cursor<'_, '_, u8, u64, (), u32>>() == 16);
};

#[derive(Clone, Copy)]
pub struct Mark(Option<Link>);

pub struct Marks<const N: usize>([cell::Cell<Mark>; N]);

pub trait Layout {
    fn initial(mark: Mark) -> Self;
}

impl<const N: usize> Layout for Marks<N> {
    fn initial(mark: Mark) -> Self {
        Self([mark; N].map(cell::Cell::new))
    }
}

impl<A: Layout, B: Layout> Layout for (A, B) {
    fn initial(mark: Mark) -> Self {
        (A::initial(mark), B::initial(mark))
    }
}

const _: () = {
    assert!(mem::size_of::<Marks<0>>() == 0);
    assert!(mem::size_of::<Marks<2>>() == 8);
};

pub struct Walk<'a, M, C> {
    cursor: C,
    marks: &'a M,
}

impl<'a, 's, M, H, D, P, S> Walk<'a, M, Cursor<'a, 's, H, D, P, S>> {
    pub fn borrow(&mut self) -> Walk<'a, M, &mut Cursor<'a, 's, H, D, P, S>> {
        Walk {
            cursor: &mut self.cursor,
            marks: self.marks,
        }
    }
}

impl<'a, A, B, C> Walk<'a, (A, B), &mut C> {
    pub fn left(&mut self) -> Walk<'a, A, &mut C> {
        Walk {
            cursor: self.cursor,
            marks: &self.marks.0,
        }
    }

    pub fn right(&mut self) -> Walk<'a, B, &mut C> {
        Walk {
            cursor: self.cursor,
            marks: &self.marks.1,
        }
    }
}

impl<'a, 's, M, H, D, P, S> Walk<'a, M, &mut Cursor<'a, 's, H, D, P, S>> {
    pub fn plain(&mut self) -> Walk<'a, (), &mut Cursor<'a, 's, H, D, P, S>> {
        self.cursor.walk()
    }

    pub fn payload(&self) -> &'a P {
        self.cursor.payload()
    }

    pub fn shift(&mut self) -> Option<(H, &'a cell::Cell<D>)>
    where
        H: Copy,
    {
        self.cursor.shift()
    }

    pub fn state(&mut self) -> &mut S {
        &mut self.cursor.state
    }

    pub fn cursor(&self) -> Cursor<'a, 's, H, D, P, S>
    where
        S: Copy,
    {
        *self.cursor
    }
}

impl<H, D, P, S, const N: usize> Walk<'_, Marks<N>, &mut Cursor<'_, '_, H, D, P, S>> {
    pub fn save<const I: usize>(&self) {
        const { assert!(I < N) };
        self.marks.0[I].set(Mark(self.cursor.next));
    }
}
