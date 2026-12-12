use crate::{
    buffer::{self, segments, write::consume},
    depot::{
        arena::linked::{self, fifo::ends},
        capacity,
    },
    mem::{self, Rejected},
};
use std::{
    convert::Infallible,
    marker::PhantomData,
    mem::ManuallyDrop,
    num::NonZero,
    ops::{Deref, Range},
};

mod chain;
mod links;
mod occupied;
mod retire;
mod state;
use chain::{grow_converted, grow_inline, grow_pair, promote_inline};
use links::{
    Multi, Place, Short, Single, append_input, append_links, append_one, clear, fresh, initial_pair, insert_node, insert_one,
    move_owner, transfer, try_existing,
};
pub(super) use occupied::{Bound, Occupied};
pub(super) use retire::Retirement;
pub(super) use state::State;

pub struct Lane<'d, H: Deref<Target = segments::raw::Plain<'d>>, const IMPORT: bool = false> {
    pub(super) root: H,
    pub(super) live: Option<Live>,
    pub(super) life: PhantomData<&'d ()>,
}

type Owned<'d> = mem::raw::Owner<segments::raw::Plain<'d>>;

const _: () = {
    assert!(size_of::<Lane<'static, &segments::raw::Plain<'static>>>() == 2 * size_of::<usize>());
    assert!(size_of::<Lane<'static, Owned<'static>, true>>() == 2 * size_of::<usize>());
};

#[derive(Debug)]
#[repr(transparent)]
pub(super) struct Live(NonZero<usize>);

impl Live {
    const SINGLE: NonZero<usize> = NonZero::<isize>::MIN.cast_unsigned();
    const MULTI: usize = 1usize << (usize::BITS - 2);

    pub(super) const fn decode(&self) -> Occupied {
        let index = linked::raw::Index::new(self.0.get() as u32);
        if self.0.get() & Self::MULTI == 0 {
            Occupied::Single(index)
        } else {
            Occupied::Multi(index)
        }
    }

    pub(super) fn single(index: linked::raw::Index) -> Self {
        Self(Self::SINGLE | index.raw() as usize)
    }

    pub(super) fn multi(index: linked::raw::Index) -> Self {
        Self(Self::single(index).0 | Self::MULTI)
    }
}

impl<'p, 'd> Lane<'d, &'p segments::raw::Plain<'d>> {
    pub fn new(root: &'p segments::raw::Plain<'d>) -> Self {
        Self {
            root,
            live: None,
            life: PhantomData,
        }
    }
}

impl<'d> Lane<'d, Owned<'d>> {
    pub fn from_owner(root: Owned<'d>) -> Self {
        Self {
            root,
            live: None,
            life: PhantomData,
        }
    }
}

impl<'d, H: Deref<Target = segments::raw::Plain<'d>>> Lane<'d, H> {
    pub fn try_take(
        &mut self,
        range: Range<usize>,
    ) -> Result<Option<segments::raw::Data<'d, (), Infallible>>, segments::Error> {
        let start = NonZero::new(range.start);
        if let Some(start) = start
            && start.get() > range.end
        {
            return Err(segments::Error::Boundary(consume::Error::new(
                start,
                self.len(),
            )));
        }
        let Some(amount) = NonZero::new(range.end) else {
            return Ok(None);
        };
        let mut data = Occupied::try_cut(self.lent(), amount)?;
        if let Some(start) = start {
            if start == amount {
                return Ok(None);
            }
            unsafe { data.cut::<0>(start).discard() };
        }
        Ok(Some(data))
    }
}

impl<'d, H: Deref<Target = segments::raw::Plain<'d>>> Lane<'d, H, true> {
    pub fn try_append<I: Copy>(
        &mut self,
        input: segments::raw::Data<'d, I, Infallible>,
    ) -> Result<(), Rejected<segments::raw::Data<'d, I, Infallible>, segments::Error>> {
        let left = self.live.as_ref().map(Live::decode);
        let mut input = ManuallyDrop::new(input);
        match unsafe { append_input::<1, I>(&self.root, &mut self.live, left, &mut input) } {
            Ok(()) => Ok(()),
            Err(error) => Err(Rejected::new(ManuallyDrop::into_inner(input), error)),
        }
    }
}

impl<'d, H: Deref<Target = segments::raw::Plain<'d>>, const IMPORT: bool> Lane<'d, H, IMPORT> {
    fn bound(&self) -> Option<Bound<'_, segments::raw::Run<'d>>> {
        let state = self.live.as_ref()?.decode();
        Some(Bound {
            root: &self.root,
            state,
        })
    }

    pub fn clear(&mut self) {
        if let Some(old) = self.live.take() {
            unsafe { old.decode().clear(&*self.root) };
        }
    }

    pub fn is_empty(&self) -> bool {
        self.live.is_none()
    }

    pub fn len(&self) -> usize {
        match self.bound() {
            Some(bound) => bound.len().get(),
            None => 0,
        }
    }

    pub fn count(&self) -> segments::Count {
        match self.bound() {
            Some(bound) => bound.count(),
            None => segments::Count::EMPTY,
        }
    }

    pub fn contiguous(&self) -> Option<&[u8]> {
        match self.bound() {
            None => Some(&[]),
            Some(Bound {
                root,
                state: Occupied::Single(index),
            }) => Some(unsafe { root.nodes.value(index) }.as_ref()),
            Some(Bound {
                state: Occupied::Multi(_),
                ..
            }) => None,
        }
    }

    pub fn chunks(&self) -> segments::raw::Cursor<'_, 'd, Infallible> {
        match self.bound() {
            Some(bound) => segments::raw::Cursor::plain(bound),
            None => segments::raw::Cursor::empty(),
        }
    }

    pub fn try_push(
        &mut self,
        owner: segments::raw::Run<'d>,
    ) -> Result<(), Rejected<segments::raw::Run<'d>, segments::Error>> {
        self.lent().try_push(owner)
    }

    pub fn try_replace(
        &mut self,
        owner: Option<segments::raw::Run<'d>>,
    ) -> Result<(), Rejected<segments::raw::Run<'d>, segments::Error>> {
        self.lent().try_replace(owner)
    }

    pub fn try_consume(&mut self, amount: usize) -> Result<(), consume::Error> {
        match NonZero::new(amount) {
            Some(amount) => Retirement::skip(self.lent(), amount),
            None => Ok(()),
        }
    }

    pub fn pop(&mut self) -> Option<segments::raw::Run<'d>> {
        self.lent().pop()
    }

    fn lent(&mut self) -> Lent<'_, 'd> {
        Lent {
            pool: &self.root,
            live: &mut self.live,
        }
    }
}

pub(super) struct Lent<'a, 'd> {
    pool: &'a segments::raw::Plain<'d>,
    live: &'a mut Option<Live>,
}

const _: () = assert!(size_of::<Lent<'static, 'static>>() == 2 * size_of::<usize>());

impl<'d> Lent<'_, 'd> {
    fn try_push(
        self,
        owner: segments::raw::Run<'d>,
    ) -> Result<(), Rejected<segments::raw::Run<'d>, segments::Error>> {
        let left = self.live.as_ref().map(Live::decode);
        let mut owner = ManuallyDrop::new(owner);
        match unsafe { insert_node(self.pool, self.live, left, &mut owner) } {
            Ok(()) => Ok(()),
            Err(error) => Err(Rejected::new(ManuallyDrop::into_inner(owner), error)),
        }
    }

    fn try_replace(
        self,
        owner: Option<segments::raw::Run<'d>>,
    ) -> Result<(), Rejected<segments::raw::Run<'d>, segments::Error>> {
        let pool = self.pool;
        let old = self.live.as_ref().map(Live::decode);
        let Some(owner) = owner else {
            if let Some(old) = old {
                *self.live = None;
                unsafe { old.clear(pool) };
            }
            return Ok(());
        };
        match old {
            None => return self.try_push(owner),
            Some(Occupied::Single(index)) => unsafe { *pool.nodes.value_ptr(index) = owner },
            Some(Occupied::Multi(index)) => {
                let row = unsafe { linked::raw::Live::detached(&pool.rows, index) };
                let mut head = row.get().links.head_raw();
                let tail = row.get().links.tail_raw();
                while head != tail {
                    let node = unsafe { linked::raw::Live::detached(&pool.nodes, head) };
                    head = unsafe { pool.nodes.next(head) };
                    drop(node);
                }
                unsafe { *pool.nodes.value_ptr(tail) = owner };
                *self.live = Some(Live::single(tail));
            }
        }
        Ok(())
    }

    fn pop(self) -> Option<segments::raw::Run<'d>> {
        let old = self.live.as_ref().map(Live::decode)?;
        let (live, pool) = (self.live, self.pool);
        let head = match old {
            Occupied::Single(index) => {
                *live = None;
                index
            }
            Occupied::Multi(index) => {
                let row = unsafe { &mut *pool.rows.value_ptr(index) };
                let head = row.links.head_raw();
                if row.totals.nodes.get() == 2 {
                    *live = Some(Live::single(row.links.tail_raw()));
                    drop(unsafe { linked::raw::Live::detached(&pool.rows, index) });
                } else {
                    let owner = unsafe { pool.nodes.value(head) };
                    unsafe {
                        row.remove_front(
                            pool.nodes.next(head),
                            owner.len().get(),
                            buffer::Residency::resident(owner),
                        )
                    };
                }
                head
            }
        };
        Some(unsafe { pool.nodes.take::<_, true>(head) })
    }
}

impl<'d, H: Deref<Target = segments::raw::Plain<'d>>, const IMPORT: bool> Drop
    for Lane<'d, H, IMPORT>
{
    fn drop(&mut self) {
        if let Some(old) = &self.live {
            unsafe { old.decode().clear(&*self.root) };
        }
    }
}

pub(super) trait Destination<'a, 'd: 'a> {
    type Edge;
    type Output;

    fn pool(&self) -> &'a super::Plain<'d>;

    fn left(&self) -> Option<&Bound<'a, super::Run<'d>>>;

    fn hold(pool: &super::Plain<'d>) -> Result<Self::Edge, segments::Error>;

    unsafe fn install(
        self,
        edge: Self::Edge,
        incoming: ends::Exclusive<linked::raw::Index>,
        total: super::Totals<()>,
        row: Option<linked::raw::Index>,
    ) -> Self::Output;
}

pub(super) struct Existing<'a, 'd> {
    key: &'a mut Live,
    old: Bound<'a, super::Run<'d>>,
}

impl<'a, 'd> From<&'a mut super::Held<super::Run<'d>>> for Existing<'a, 'd> {
    fn from(held: &'a mut super::Held<super::Run<'d>>) -> Self {
        let old = Bound {
            root: &*held.root,
            state: held.key.decode(),
        };
        Self {
            key: &mut held.key,
            old,
        }
    }
}

impl<'a, 'd: 'a> Destination<'a, 'd> for Existing<'a, 'd> {
    type Edge = ();
    type Output = ();

    fn pool(&self) -> &'a super::Plain<'d> {
        self.old.root
    }

    fn left(&self) -> Option<&Bound<'a, super::Run<'d>>> {
        Some(&self.old)
    }

    fn hold(_: &super::Plain<'d>) -> Result<(), segments::Error> {
        Ok(())
    }

    unsafe fn install(
        self,
        (): (),
        incoming: ends::Exclusive<linked::raw::Index>,
        total: super::Totals<()>,
        row: Option<linked::raw::Index>,
    ) {
        let Bound { root, state } = self.old;
        unsafe { links::append_links::<_, _, false>(root, self.key, &state, incoming, total, row) }
    }
}

pub(super) struct Fresh<'a, 'd>(pub(super) &'a super::Plain<'d>);

impl<'a, 'd: 'a> Destination<'a, 'd> for Fresh<'a, 'd> {
    type Edge = mem::raw::Owner<super::Plain<'d>>;
    type Output = (Self::Edge, Live);

    fn pool(&self) -> &'a super::Plain<'d> {
        self.0
    }

    fn left(&self) -> Option<&Bound<'a, super::Run<'d>>> {
        None
    }

    fn hold(pool: &super::Plain<'d>) -> Result<Self::Edge, segments::Error> {
        pool.try_hold().map_err(segments::Error::Retain)
    }

    unsafe fn install(
        self,
        edge: Self::Edge,
        incoming: ends::Exclusive<linked::raw::Index>,
        total: super::Totals<()>,
        row: Option<linked::raw::Index>,
    ) -> Self::Output {
        (edge, unsafe { links::fresh(self.0, incoming, total, row) })
    }
}

/// # Safety
/// The occupied source and sole keys match distinct roots. A supplied prefix is proper.
pub(super) unsafe fn try_move<'a, 'd: 'a, D: Destination<'a, 'd>>(
    target: D,
    origin: &mut super::Held<super::Run<'d>>,
    prefix: Option<NonZero<usize>>,
) -> Result<D::Output, segments::Error> {
    let pool = target.pool();
    let left = target.left();
    let row = left.and_then(|left| left.state.row());
    let right = Bound {
        root: &*origin.root,
        state: origin.key.decode(),
    };
    let (input, source) = (right.root, &mut origin.key);
    let (edge, incoming, total) = match prefix {
        None => {
            let added = right.totals();
            let total = match left {
                None => added,
                Some(left) => left.totals().try_join(added)?,
            };
            let nodes = capacity::Count::new(added.nodes.get());
            pool.admit(nodes, row.is_none() && total.nodes.get() > 1)?;
            let edge = D::hold(pool)?;
            let moved =
                unsafe { links::transfer::<_, _, _, _, 1>(pool, input, &right.state, nodes, row) };
            (edge, moved, total)
        }
        Some(amount) => {
            let (selected, []) = unsafe { super::Selection::new::<0>(right, amount) };
            let cut = selected.boundary.map(super::Boundary::retain).transpose()?;
            let total = match left {
                None => selected.prefix.total,
                Some(left) => left.totals().try_join(selected.prefix.total)?,
            };
            pool.admit(
                capacity::Count::new(selected.prefix.total.nodes.get()),
                row.is_none() && total.nodes.get() > 1,
            )?;
            let edge = D::hold(pool)?;
            let split = unsafe { super::Split::insert(cut, pool) };
            let moved = unsafe { selected.prefix.transfer(input, source, pool, split) };
            (edge, moved, total)
        }
    };
    Ok(unsafe { target.install(edge, incoming, total, row) })
}
