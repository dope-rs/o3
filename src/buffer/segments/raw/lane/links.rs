use crate::{
    buffer::segments::{self, assembly::total},
    depot::{
        arena::linked::{self, fifo::ends},
        capacity,
    },
    mem,
};
use std::{convert::Infallible, mem::replace, num::NonZero, ptr};

pub(in crate::buffer::segments::raw) unsafe fn transfer<S, T: From<S>, L, K, const N: usize>(
    output: &segments::raw::Header<T, K>,
    input: &segments::raw::Header<S, L>,
    original: &segments::raw::Occupied,
    count: capacity::Count,
    row: Option<linked::raw::Index>,
) -> ends::Exclusive<linked::raw::Index> {
    let links = unsafe { original.links(input) };
    let links = if const { N == 0 } {
        links
    } else {
        unsafe { linked::raw::Reserve::new(&output.nodes, count).move_from(&input.nodes, links) }
    };
    if let Some(index) = original.row()
        && (N != 0 || row != Some(index))
    {
        drop(unsafe { linked::raw::Live::detached(&input.rows, index) });
    }
    links
}

pub(in crate::buffer::segments::raw) unsafe fn fresh<T, L>(
    root: &segments::raw::Header<T, L>,
    incoming: ends::Exclusive<linked::raw::Index>,
    total: segments::raw::Totals<L>,
    row: Option<linked::raw::Index>,
) -> segments::raw::Live {
    if total.nodes.get() == 1 {
        return segments::raw::Live::single(incoming.head_raw());
    }
    unsafe { root.publish(incoming, total, row) }
}

pub(in crate::buffer::segments::raw) unsafe fn append_links<T, L, const FRONT: bool>(
    root: &segments::raw::Header<T, L>,
    target: &mut impl From<segments::raw::Live>,
    old: &segments::raw::Occupied,
    incoming: ends::Exclusive<linked::raw::Index>,
    total: segments::raw::Totals<L>,
    row: Option<linked::raw::Index>,
) {
    match *old {
        segments::raw::Occupied::Single(index) => unsafe {
            Single::new(index, root).link::<FRONT>(target, incoming, total, row)
        },
        segments::raw::Occupied::Multi(index) => unsafe {
            Multi::new(index, root).link::<FRONT>(target, incoming, total, row)
        },
    }
}

pub(in crate::buffer::segments::raw) struct Short<L> {
    pub(in crate::buffer::segments::raw) space: segments::raw::Space,
    pub(in crate::buffer::segments::raw) before: NonZero<u32>,
    pub(in crate::buffer::segments::raw) total: segments::raw::Totals<L>,
}

pub(super) trait Place<T, L>: Sized {
    const ROW: bool;

    fn pool(&self) -> &segments::raw::Header<T, L>;

    fn state(&self) -> segments::raw::Occupied;

    fn totals(&self) -> segments::raw::Totals<L>
    where
        L: Copy,
        segments::raw::Totals<L>: for<'x> From<&'x T>;

    fn link<const FRONT: bool>(
        self,
        target: &mut impl From<segments::raw::Live>,
        incoming: ends::Exclusive<linked::raw::Index>,
        total: segments::raw::Totals<L>,
        row: Option<linked::raw::Index>,
    );

    unsafe fn push<S, const FRONT: bool>(
        self,
        target: &mut impl From<segments::raw::Live>,
        value: *mut S,
        added: segments::raw::Totals<L>,
    ) -> Result<Result<(), Short<L>>, total::Error>
    where
        T: From<S>,
        L: segments::raw::Logical,
        segments::raw::Totals<L>: for<'x> From<&'x T>,
    {
        let prior = self.totals();
        let total = if FRONT {
            added.try_join(prior)
        } else {
            prior.try_join(added)
        }?;
        if let Err(space) = self.pool().admit(capacity::Count::new(1), Self::ROW) {
            return Ok(Err(Short {
                space,
                before: prior.nodes,
                total,
            }));
        }
        let incoming = unsafe { insert_one(self.pool(), value) };
        self.link::<FRONT>(target, incoming, total, None);
        Ok(Ok(()))
    }
}

pub(super) struct Single<'a, T, L> {
    index: linked::raw::Index,
    pool: &'a segments::raw::Header<T, L>,
}

pub(super) struct Multi<'a, T, L> {
    index: linked::raw::Index,
    row: &'a mut segments::raw::Descriptor<L>,
    pool: &'a segments::raw::Header<T, L>,
}

impl<'a, T, L> Single<'a, T, L> {
    pub(super) unsafe fn new(
        index: linked::raw::Index,
        pool: &'a segments::raw::Header<T, L>,
    ) -> Self {
        Self { index, pool }
    }
}

impl<'a, T, L> Multi<'a, T, L> {
    pub(super) unsafe fn new(
        index: linked::raw::Index,
        pool: &'a segments::raw::Header<T, L>,
    ) -> Self {
        Self {
            index,
            // SAFETY: this target retains its original descriptor exclusively.
            row: unsafe { &mut *pool.rows.value_ptr(index) },
            pool,
        }
    }
}

impl<T, L> Place<T, L> for Single<'_, T, L> {
    const ROW: bool = true;

    fn pool(&self) -> &segments::raw::Header<T, L> {
        self.pool
    }

    fn state(&self) -> segments::raw::Occupied {
        segments::raw::Occupied::Single(self.index)
    }

    fn totals(&self) -> segments::raw::Totals<L>
    where
        L: Copy,
        segments::raw::Totals<L>: for<'x> From<&'x T>,
    {
        segments::raw::Totals::from(unsafe { self.pool.nodes.value(self.index) })
    }

    fn link<const FRONT: bool>(
        self,
        target: &mut impl From<segments::raw::Live>,
        incoming: ends::Exclusive<linked::raw::Index>,
        total: segments::raw::Totals<L>,
        row: Option<linked::raw::Index>,
    ) {
        let prior = unsafe { ends::Exclusive::from_ends(self.index, self.index) };
        let (mut first, last) = if FRONT {
            (incoming, prior)
        } else {
            (prior, incoming)
        };
        unsafe { first.append_chain(&self.pool.nodes, last) };
        *target = unsafe { self.pool.publish(first, total, row) }.into();
    }
}

impl<T, L> Place<T, L> for Multi<'_, T, L> {
    const ROW: bool = false;

    fn pool(&self) -> &segments::raw::Header<T, L> {
        self.pool
    }

    fn state(&self) -> segments::raw::Occupied {
        segments::raw::Occupied::Multi(self.index)
    }

    fn totals(&self) -> segments::raw::Totals<L>
    where
        L: Copy,
        segments::raw::Totals<L>: for<'x> From<&'x T>,
    {
        self.row.totals
    }

    fn link<const FRONT: bool>(
        self,
        _: &mut impl From<segments::raw::Live>,
        incoming: ends::Exclusive<linked::raw::Index>,
        total: segments::raw::Totals<L>,
        _: Option<linked::raw::Index>,
    ) {
        let last = if FRONT {
            replace(&mut self.row.links, incoming)
        } else {
            incoming
        };
        unsafe { self.row.links.append_chain(&self.pool.nodes, last) };
        self.row.totals = total;
    }
}

pub(in crate::buffer::segments::raw) unsafe fn try_existing<
    S,
    T: From<S>,
    L,
    K,
    const N: usize,
    const FRONT: bool,
>(
    output: &segments::raw::Header<T, K>,
    target: &mut impl From<segments::raw::Live>,
    origin: &mut mem::raw::Owner<segments::raw::Header<S, L>>,
    left: &segments::raw::Occupied,
    right: &segments::raw::Occupied,
    nodes: [capacity::Count; N],
    total: segments::raw::Totals<K>,
) -> Result<(), segments::raw::Space> {
    let row = match left.row() {
        None if N == 0 => right.row(),
        row => row,
    };
    let extra = nodes.first().copied().unwrap_or(capacity::Count::EMPTY);
    output.admit(extra, row.is_none())?;
    let incoming = unsafe { transfer::<_, _, _, _, N>(output, &**origin, right, extra, row) };
    drop(unsafe { ptr::read(origin) });
    unsafe { append_links::<_, _, FRONT>(output, target, left, incoming, total, row) };
    Ok(())
}

pub(in crate::buffer::segments::raw) unsafe fn initial_pair<A, B, T: From<A> + From<B>, L>(
    root: &segments::raw::Header<T, L>,
    left: *mut A,
    right: *mut B,
    total: segments::raw::Totals<L>,
) -> segments::raw::Live {
    let mut links = unsafe { insert_one(root, left) };
    let last = unsafe { insert_one(root, right) };
    unsafe { links.append_chain(&root.nodes, last) };
    unsafe { root.publish(links, total, None) }
}

/// # Safety
/// This static phase owns the initialized single node or complete row
/// partition at index in this retained root.
pub(in crate::buffer::segments::raw) unsafe fn clear<const MANY: bool, T, L>(
    root: &segments::raw::Header<T, L>,
    index: linked::raw::Index,
) {
    if MANY {
        let row = unsafe { linked::raw::Live::detached(&root.rows, index) };
        drop(unsafe { linked::raw::Drain::new(&root.nodes, row.get().links.head_raw()) });
        drop(row);
    } else {
        drop(unsafe { linked::raw::Live::detached(&root.nodes, index) });
    }
}

pub(in crate::buffer::segments::raw) unsafe fn append_input<'d, const N: usize, I: Copy>(
    pool: &segments::raw::Plain<'d>,
    target: &mut impl From<segments::raw::Live>,
    left: Option<segments::raw::Occupied>,
    source: &mut segments::raw::Data<'d, I, Infallible>,
) -> Result<(), segments::Error> {
    match &mut source.state {
        segments::raw::State::Contiguous { owner, .. } => {
            unsafe { insert_node(pool, target, left, owner) }?
        }
        segments::raw::State::Plain(segments::raw::Held { root, key }) => {
            match left {
                None if N == 0 => *target = unsafe { ptr::read(key) }.into(),
                left => {
                    let right = segments::raw::Bound {
                        root: if const { N == 0 } { pool } else { &**root },
                        state: key.decode(),
                    };
                    let added = right.totals();
                    let total = match left {
                        None => added,
                        Some(state) => segments::raw::Bound { root: pool, state }
                            .totals()
                            .try_join(added)?,
                    };
                    unsafe {
                        right.state.append::<_, _, N>(
                            pool,
                            target,
                            left,
                            [(right.root, capacity::Count::new(added.nodes.get())); N],
                            total,
                        )?;
                    }
                }
            }
            let original = unsafe { ptr::read(root) };
            drop(original);
            return Ok(());
        }
        segments::raw::State::Ranges { ranges, .. }
        | segments::raw::State::Ranged(_, ranges) => match *ranges {},
    }
    Ok(())
}

pub(in crate::buffer::segments::raw) unsafe fn insert_node<'d>(
    pool: &segments::raw::Plain<'d>,
    key: &mut impl From<segments::raw::Live>,
    left: Option<segments::raw::Occupied>,
    owner: &mut segments::raw::Run<'d>,
) -> Result<(), segments::Error> {
    let Some(state) = left else {
        let Some(node) = linked::raw::Vacant::try_new(&pool.nodes) else {
            return Err(segments::Error::SegmentCapacity(capacity::Shortage::ONE));
        };
        let index = unsafe { node.insert(ptr::read(owner)).into_index() };
        *key = segments::raw::Live::single(index).into();
        return Ok(());
    };
    let added = segments::raw::Totals::from(&*owner);
    unsafe { append_one::<_, _, _, false>(pool, key, state, owner, added) }?
        .map_err(|short| short.space)?;
    Ok(())
}

/// # Safety
/// The key exclusively owns the occupied partition and the value supplies
/// one disjoint node whose totals are added.
pub(super) unsafe fn append_one<S, T: From<S>, L: segments::raw::Logical, const FRONT: bool>(
    root: &segments::raw::Header<T, L>,
    key: &mut impl From<segments::raw::Live>,
    old: segments::raw::Occupied,
    value: *mut S,
    added: segments::raw::Totals<L>,
) -> Result<Result<(), Short<L>>, total::Error>
where
    segments::raw::Totals<L>: for<'x> From<&'x T>,
{
    match old {
        segments::raw::Occupied::Single(index) => unsafe {
            Single::new(index, root).push::<S, FRONT>(key, value, added)
        },
        segments::raw::Occupied::Multi(index) => unsafe {
            Multi::new(index, root).push::<S, FRONT>(key, value, added)
        },
    }
}

pub(in crate::buffer::segments::raw) unsafe fn insert_one<S, T: From<S>, L>(
    output: &segments::raw::Header<T, L>,
    value: *mut S,
) -> ends::Exclusive<linked::raw::Index> {
    let index = unsafe {
        linked::raw::Vacant::insert_one(&output.nodes, T::from(ptr::read(value))).into_index()
    };
    unsafe { ends::Exclusive::from_ends(index, index) }
}

pub(in crate::buffer::segments::raw) unsafe fn move_owner<S, T: From<S>, L, K>(
    target: &segments::raw::Header<T, K>,
    root: &mut mem::raw::Owner<segments::raw::Header<S, L>>,
    key: &segments::raw::Occupied,
    count: NonZero<u32>,
) -> ends::Exclusive<linked::raw::Index> {
    let links = unsafe {
        transfer::<_, _, _, _, 1>(
            target,
            &**root,
            key,
            capacity::Count::new(count.get()),
            None,
        )
    };
    drop(unsafe { ptr::read(root) });
    links
}
