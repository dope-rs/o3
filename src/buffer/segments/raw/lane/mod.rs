use crate::{
    buffer::{self, segments, write::consume},
    depot::arena::linked::{self, fifo::ends},
    mem::{self, Rejected, credit, slot},
};
use std::{
    convert::Infallible,
    marker::PhantomData,
    mem::ManuallyDrop,
    num::NonZero,
    ops::{Deref, Range},
};

mod chain;
mod import;
mod links;
mod occupied;
mod retire;
mod state;
use chain::{grow_converted, grow_inline, grow_pair, promote_inline};
pub(in crate::buffer::segments::raw) use import::Import;
use links::{
    Multi, Place, Short, Single, absorb, append_links, append_one, clear, fresh, initial_pair,
    insert_one, join_same, move_owner, publish, try_existing,
};
pub(in crate::buffer::segments::raw) use occupied::{Bound, Occupied};
pub(in crate::buffer::segments::raw) use retire::Retirement;
pub(in crate::buffer::segments::raw) use state::State;

#[derive(Debug)]
#[repr(transparent)]
pub(super) struct Live(pub(super) NonZero<usize>);

impl Live {
    const SINGLE: NonZero<usize> = NonZero::<isize>::MIN.cast_unsigned();
    const MULTI: usize = 1usize << (usize::BITS - 2);

    const fn index(&self) -> linked::raw::Index {
        linked::raw::Index::new(self.0.get() as u32)
    }

    pub(super) const fn decode(&self) -> Occupied {
        let index = self.index();
        if self.0.get() & Self::MULTI == 0 {
            Occupied::Single(index)
        } else {
            Occupied::Multi(index)
        }
    }

    /// # Safety
    /// Immediately install the grant in the partition retaining its store.
    pub(super) unsafe fn slot<T: super::Published>(
        node: linked::raw::Live<T, &linked::raw::Store<T>>,
    ) -> Self {
        let index = unsafe { node.into_index() };
        let tag = if T::ROW { Self::MULTI } else { 0 };
        Self(Self::SINGLE | tag | index.raw() as usize)
    }

    /// # Safety
    /// These exclusive ends own one initialized node in this partition.
    pub(super) unsafe fn sole(links: ends::Exclusive<linked::raw::Index>) -> Self {
        Self(Self::SINGLE | links.head_raw().raw() as usize)
    }

    pub(super) fn tail<L>(row: &super::Descriptor<L>) -> Self {
        Self(Self::SINGLE | row.links.tail_raw().raw() as usize)
    }

    pub(super) fn suffix(prefix: &super::Prefix) -> Self {
        Self(Self::SINGLE | prefix.successor().raw() as usize)
    }
}

pub(in crate::buffer::segments::raw) unsafe fn join_plain<'d>(
    target: &mut super::Held<super::Run<'d>>,
    source: slot::Occupied<'_, super::Held<super::Run<'d>>>,
) -> Result<(), segments::Error> {
    let left = Bound::from(&*target);
    let right = Bound::from(&*source);
    let total = match left.totals().try_join(right.totals()) {
        Ok(total) => total,
        Err(error) => {
            source.detach();
            return Err(error.into());
        }
    };
    let (left, right) = (left.state, right.state);
    unsafe { join_same(target, &left, source, &right, total) }?;
    Ok(())
}

pub struct Lane<'d, H: Deref<Target = segments::raw::Plain<'d>>, const IMPORT: bool = false> {
    pub(in crate::buffer::segments::raw) root: H,
    pub(in crate::buffer::segments::raw) live: Option<super::Live>,
    pub(in crate::buffer::segments::raw) life: PhantomData<&'d ()>,
}

type Owned<'d> = mem::raw::Owner<segments::raw::Plain<'d>>;

const _: () = {
    assert!(size_of::<Lane<'static, &segments::raw::Plain<'static>>>() == 2 * size_of::<usize>());
    assert!(size_of::<Lane<'static, Owned<'static>, true>>() == 2 * size_of::<usize>());
};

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
            unsafe {
                segments::raw::Cut::<0>::new(segments::raw::Proper {
                    source: &mut data,
                    amount: start,
                })
            }
            .discard();
        }
        Ok(Some(data))
    }
}

impl<'d, H: Deref<Target = segments::raw::Plain<'d>>> Lane<'d, H, true> {
    pub fn try_append<I: Copy>(
        &mut self,
        input: segments::raw::Data<'d, I, Infallible>,
    ) -> Result<(), Rejected<segments::raw::Data<'d, I, Infallible>, segments::Error>> {
        let (state, cause) = match input.state {
            State::Contiguous { owner, inline } => {
                let Err(error) = self.lent().try_push(owner) else {
                    return Ok(());
                };
                let (owner, cause) = error.into_parts();
                (State::Contiguous { owner, inline }, cause)
            }
            State::Plain(held) => {
                let Err(error) = occupied::import(self, held) else {
                    return Ok(());
                };
                let (held, cause) = error.into_parts();
                (State::Plain(held), cause)
            }
            State::Ranges { ranges, .. } | State::Ranged(_, ranges) => match ranges {},
        };
        Err(Rejected::new(segments::raw::Data { state }, cause))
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
        super::length(self.bound())
    }

    pub fn count(&self) -> segments::Count {
        super::counts(self.bound()).0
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
        super::chunks(self.bound())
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
        let Some(owner) = owner else {
            self.clear();
            return Ok(());
        };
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

pub(in crate::buffer::segments::raw) struct Lent<'a, 'd> {
    pool: &'a segments::raw::Plain<'d>,
    live: &'a mut Option<super::Live>,
}

const _: () = assert!(size_of::<Lent<'static, 'static>>() == 2 * size_of::<usize>());

impl<'d> Lent<'_, 'd> {
    fn try_push(
        self,
        owner: segments::raw::Run<'d>,
    ) -> Result<(), Rejected<segments::raw::Run<'d>, segments::Error>> {
        let Some(old) = self.live.as_ref().map(super::Live::decode) else {
            let Some(node) = linked::raw::Vacant::try_new(&self.pool.nodes) else {
                return Err(Rejected::new(
                    owner,
                    segments::Error::SegmentCap(credit::Error::ONE),
                ));
            };
            *self.live = Some(unsafe { super::Live::slot(node.insert(owner)) });
            return Ok(());
        };
        let added = segments::raw::Totals::from(&owner);
        let mut owner = ManuallyDrop::new(owner);
        let value = unsafe { slot::raw::Guard::occupied(&mut *owner) };
        let bound = Bound {
            root: self.pool,
            state: old,
        };
        let cause = match unsafe { append_one::<_, _, _, false>(bound, self.live, value, added) } {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(short)) => short.space.into(),
            Err(error) => error.into(),
        };
        Err(Rejected::new(ManuallyDrop::into_inner(owner), cause))
    }

    fn try_replace(
        self,
        owner: segments::raw::Run<'d>,
    ) -> Result<(), Rejected<segments::raw::Run<'d>, segments::Error>> {
        let pool = self.pool;
        match self.live.as_ref().map(super::Live::decode) {
            None => return self.try_push(owner),
            Some(Occupied::Single(index)) => *super::Claim(&pool.nodes, index).borrow() = owner,
            Some(Occupied::Multi(index)) => {
                let row = super::Claim(&pool.rows, index).live();
                let mut head = row.get().links.head_raw();
                let survivor = super::Live::tail(row.get());
                let tail = survivor.index();
                while head != tail {
                    let member = super::Claim(&pool.nodes, head);
                    head = member.next();
                    drop(member.live());
                }
                *super::Claim(&pool.nodes, tail).borrow() = owner;
                *self.live = Some(survivor);
            }
        }
        Ok(())
    }

    fn pop(self) -> Option<segments::raw::Run<'d>> {
        let old = self.live.as_ref().map(super::Live::decode)?;
        let (live, pool) = (self.live, self.pool);
        let head = match old {
            Occupied::Single(index) => {
                *live = None;
                index
            }
            Occupied::Multi(index) => {
                let row = super::Claim(&pool.rows, index).borrow();
                let head = row.links.head_raw();
                if row.totals.nodes.get() == 2 {
                    *live = Some(super::Live::tail(row));
                    drop(super::Claim(&pool.rows, index).live());
                } else {
                    let mut member = super::Claim(&pool.nodes, head);
                    let next = member.next();
                    let owner = member.get_mut();
                    let removed = unsafe {
                        super::Suffix::new(row, next).removed(
                            NonZero::<u32>::MIN,
                            owner.len().get(),
                            buffer::Residency::resident(&*owner),
                        )
                    };
                    removed.advance();
                    return Some(member.take());
                }
                head
            }
        };
        Some(super::Claim(&pool.nodes, head).take())
    }
}

impl<'d, H: Deref<Target = segments::raw::Plain<'d>>, const IMPORT: bool> Drop
    for Lane<'d, H, IMPORT>
{
    fn drop(&mut self) {
        if let Some(bound) = self.bound() {
            unsafe { bound.state.clear(bound.root) };
        }
    }
}
