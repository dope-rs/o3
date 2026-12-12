use crate::{
    buffer::{segments, write::consume},
    depot::{
        arena::linked::{self, fifo::ends},
        capacity,
    },
};
use std::{convert::Infallible, num::NonZero, ptr};

/// A decoded key whose retained owner is known to be nonempty.
#[derive(Clone, Copy)]
pub(in crate::buffer::segments::raw) enum Occupied {
    Single(linked::raw::Index),
    Multi(linked::raw::Index),
}
impl Occupied {
    /// # Safety
    /// key solely owns this unborrowed partition; root remains live through its return.
    /// Afterward the consumed key may only be overwritten or dropped.
    pub(in crate::buffer::segments::raw) unsafe fn clear<T, L>(
        self,
        root: &segments::raw::Header<T, L>,
    ) {
        match self {
            Self::Single(index) => unsafe { super::clear::<false, _, _>(root, index) },
            Self::Multi(index) => unsafe { super::clear::<true, _, _>(root, index) },
        }
    }

    pub(in crate::buffer::segments::raw) fn row(&self) -> Option<linked::raw::Index> {
        match *self {
            Self::Single(_) => None,
            Self::Multi(index) => Some(index),
        }
    }
    pub(in crate::buffer::segments::raw) unsafe fn links<T, L>(
        &self,
        root: &segments::raw::Header<T, L>,
    ) -> ends::Exclusive<linked::raw::Index> {
        match *self {
            Self::Single(index) => unsafe { ends::Exclusive::from_ends(index, index) },
            Self::Multi(index) => unsafe { ptr::read(&root.rows.value(index).links) },
        }
    }

    /// # Safety
    /// N is zero for an already shared root, or one for a distinct input and node count.
    /// Keys are sole and disjoint.
    pub(in crate::buffer::segments::raw) unsafe fn append<T, L: Copy, const N: usize>(
        self,
        output: &segments::raw::Header<T, L>,
        target: &mut impl From<segments::raw::Live>,
        left: Option<Self>,
        origin: [(&segments::raw::Header<T, L>, capacity::Count); N],
        total: segments::raw::Totals<L>,
    ) -> Result<(), segments::Error> {
        let row = match left.as_ref().and_then(Self::row) {
            None if N == 0 => self.row(),
            row => row,
        };
        let (input, nodes) = origin
            .first()
            .copied()
            .unwrap_or((output, capacity::Count::EMPTY));
        output.admit(nodes, row.is_none() && total.nodes.get() > 1)?;
        let incoming =
            unsafe { super::transfer::<_, _, _, _, N>(output, input, &self, nodes, row) };
        match &left {
            None => *target = unsafe { super::fresh(output, incoming, total, row) }.into(),
            Some(old) => unsafe {
                super::append_links::<_, _, false>(output, target, old, incoming, total, row)
            },
        }
        Ok(())
    }

    pub(super) fn try_cut<'d>(
        lane: super::Lent<'_, 'd>,
        amount: NonZero<usize>,
    ) -> Result<segments::raw::Data<'d, (), Infallible>, segments::Error> {
        let (key, pool) = (lane.live, lane.pool);
        let state = key
            .as_ref()
            .map(segments::raw::Live::decode)
            .ok_or(segments::Error::Boundary(consume::Error::empty(amount)))?;
        let bound = Bound { root: pool, state };
        let whole = bound.len().get();
        consume::Error::check(amount.get(), whole).map_err(segments::Error::Boundary)?;
        if amount.get() == whole {
            let state = match bound.state {
                Self::Single(index) => {
                    let owner = unsafe { pool.nodes.take::<_, true>(index) };
                    *key = None;
                    segments::raw::State::Contiguous { owner, inline: () }
                }
                Self::Multi(index) => {
                    let root = pool.try_hold().map_err(segments::Error::Retain)?;
                    *key = None;
                    segments::raw::State::Plain(segments::raw::Held {
                        root,
                        key: segments::raw::Live::multi(index),
                    })
                }
            };
            return Ok(segments::raw::Data { state });
        }
        let (selected, []) = unsafe { segments::raw::Selection::new::<0>(bound, amount) };
        let cut = selected
            .boundary
            .map(segments::raw::Boundary::retain)
            .transpose()?;
        if selected.prefix.total.nodes.get() == 1 {
            let owner = match cut {
                Some(split) => split.take(),
                None => unsafe { pool.nodes.take::<_, true>(selected.prefix.first) },
            };
            unsafe { selected.prefix.suffix(pool, key, None) };
            return Ok(segments::raw::Data {
                state: segments::raw::State::Contiguous { owner, inline: () },
            });
        }
        let root = pool.try_hold().map_err(segments::Error::Retain)?;
        let donor = (selected.prefix.rest.get() == 1).then_some(selected.prefix.row);
        pool.admit(
            capacity::Count::new(u32::from(cut.is_some())),
            donor.is_none(),
        )?;
        let split = unsafe { segments::raw::Split::insert(cut, pool) };
        let key = unsafe { selected.prefix.partition(pool, key, split, donor) };
        Ok(segments::raw::Data {
            state: segments::raw::State::Plain(segments::raw::Held { root, key }),
        })
    }
}

pub(in crate::buffer::segments::raw) struct Bound<'a, T, L = ()> {
    pub(in crate::buffer::segments::raw) root: &'a segments::raw::Header<T, L>,
    pub(in crate::buffer::segments::raw) state: Occupied,
}

const _: () = assert!(
    size_of::<Bound<'static, segments::raw::Run<'static>>>() == 2 * size_of::<usize>()
);

impl<'a, T, L> From<&'a segments::raw::Held<T, L>> for Bound<'a, T, L> {
    fn from(held: &'a segments::raw::Held<T, L>) -> Self {
        Self {
            root: &held.root,
            state: held.key.decode(),
        }
    }
}

impl<T, L> Bound<'_, T, L> {
    pub(in crate::buffer::segments::raw) fn head(&self) -> linked::raw::Index {
        match self.state {
            Occupied::Single(index) => index,
            Occupied::Multi(index) => unsafe { self.root.rows.value(index) }.links.head_raw(),
        }
    }

    pub(in crate::buffer::segments::raw) fn total<P: segments::raw::Total>(&self) -> P
    where
        T: segments::raw::Measure,
        segments::raw::Totals<L>: segments::raw::Measure,
    {
        match self.state {
            Occupied::Single(index) => P::of(unsafe { self.root.nodes.value(index) }),
            Occupied::Multi(index) => P::of(&unsafe { self.root.rows.value(index) }.totals),
        }
    }
}

impl<T, L: Copy> Bound<'_, T, L> {
    pub(in crate::buffer::segments::raw) fn totals(&self) -> segments::raw::Totals<L>
    where
        segments::raw::Totals<L>: for<'x> From<&'x T>,
    {
        match self.state {
            Occupied::Single(index) => {
                segments::raw::Totals::from(unsafe { self.root.nodes.value(index) })
            }
            Occupied::Multi(index) => unsafe { self.root.rows.value(index) }.totals,
        }
    }
}

impl Bound<'_, segments::raw::Run<'_>> {
    pub(in crate::buffer::segments::raw) fn len(&self) -> NonZero<usize> {
        match self.state {
            Occupied::Single(index) => unsafe { self.root.nodes.value(index) }.len(),
            Occupied::Multi(index) => unsafe { self.root.rows.value(index) }.totals.len,
        }
    }

    pub(in crate::buffer::segments::raw) fn count(&self) -> segments::Count {
        match self.state {
            Occupied::Single(_) => segments::Count::ONE,
            Occupied::Multi(index) => {
                segments::Count::new(unsafe { self.root.rows.value(index) }.totals.nodes.get())
            }
        }
    }
}
