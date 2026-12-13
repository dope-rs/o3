use crate::{
    buffer::segments::{self, assembly::total},
    depot::{
        arena::linked::{self, fifo::ends},
        capacity,
    },
    mem::slot,
};
use std::{mem::replace, num::NonZero};

unsafe fn descriptor<T, L>(
    root: &segments::raw::Header<T, L>,
    links: ends::Exclusive<linked::raw::Index>,
    totals: segments::raw::Totals<L>,
) -> segments::raw::Live {
    let row = segments::raw::Row::Vacant(unsafe { linked::raw::Vacant::reserve(&root.rows) });
    unsafe { segments::raw::Live::slot(row.publish(segments::raw::Descriptor { links, totals })) }
}

pub(super) unsafe fn publish<T, L>(
    root: &segments::raw::Header<T, L>,
    mut first: ends::Exclusive<linked::raw::Index>,
    last: ends::Exclusive<linked::raw::Index>,
    total: segments::raw::Totals<L>,
) -> segments::raw::Live {
    unsafe { first.append_chain(&root.nodes, last) };
    unsafe { descriptor(root, first, total) }
}

pub(in crate::buffer::segments::raw) unsafe fn fresh<T, L>(
    root: &segments::raw::Header<T, L>,
    incoming: ends::Exclusive<linked::raw::Index>,
    total: segments::raw::Totals<L>,
) -> segments::raw::Live {
    if total.nodes.get() == 1 {
        return unsafe { segments::raw::Live::sole(incoming) };
    }
    unsafe { descriptor(root, incoming, total) }
}

pub(in crate::buffer::segments::raw) unsafe fn append_links<T, L, const FRONT: bool>(
    old: segments::raw::Bound<'_, T, L>,
    target: &mut impl From<segments::raw::Live>,
    incoming: ends::Exclusive<linked::raw::Index>,
    total: segments::raw::Totals<L>,
) {
    match old.state {
        segments::raw::Occupied::Single(index) => unsafe {
            Single::new(index, old.root).link::<FRONT>(target, incoming, total)
        },
        segments::raw::Occupied::Multi(index) => unsafe {
            Multi::new(index, old.root).link::<FRONT>(target, incoming, total)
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

    fn totals(&self) -> segments::raw::Totals<L>
    where
        L: Copy,
        segments::raw::Totals<L>: for<'x> From<&'x T>;

    fn link<const FRONT: bool>(
        self,
        target: &mut impl From<segments::raw::Live>,
        incoming: ends::Exclusive<linked::raw::Index>,
        total: segments::raw::Totals<L>,
    );

    unsafe fn push<S, const FRONT: bool>(
        self,
        target: &mut impl From<segments::raw::Live>,
        value: slot::Occupied<'_, S>,
        added: segments::raw::Totals<L>,
    ) -> Result<Result<(), Short<L>>, total::Error>
    where
        T: From<S>,
        L: segments::raw::Logical,
        segments::raw::Totals<L>: for<'x> From<&'x T>,
    {
        let prior = self.totals();
        let total = match prior.try_ordered::<FRONT>(added) {
            Ok(total) => total,
            Err(error) => {
                value.detach();
                return Err(error);
            }
        };
        if let Err(space) = self.pool().admit(capacity::Count::new(1), Self::ROW) {
            value.detach();
            return Ok(Err(Short {
                space,
                before: prior.nodes,
                total,
            }));
        }
        let incoming = unsafe { insert_one(self.pool(), value.into_inner()) };
        self.link::<FRONT>(target, incoming, total);
        Ok(Ok(()))
    }
}

pub(super) struct Single<'a, T, L> {
    index: linked::raw::Index,
    pool: &'a segments::raw::Header<T, L>,
}

pub(super) struct Multi<'a, T, L> {
    row: &'a mut segments::raw::Descriptor<L>,
    pool: &'a segments::raw::Header<T, L>,
}

impl<'a, T, L> Single<'a, T, L> {
    pub(super) fn detach(self) -> ends::Exclusive<linked::raw::Index> {
        unsafe { ends::Exclusive::from_ends(self.index, self.index) }
    }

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
    ) {
        let pool = self.pool;
        let prior = self.detach();
        let (first, last) = if FRONT {
            (incoming, prior)
        } else {
            (prior, incoming)
        };
        *target = unsafe { publish(pool, first, last, total) }.into();
    }
}

impl<T, L> Place<T, L> for Multi<'_, T, L> {
    const ROW: bool = false;

    fn pool(&self) -> &segments::raw::Header<T, L> {
        self.pool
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

pub(super) unsafe fn try_existing<
    'a,
    S,
    T: From<S>,
    L,
    K,
    P: Place<T, K>,
    const N: usize,
    const FRONT: bool,
>(
    place: P,
    target: &mut segments::raw::Live,
    origin: slot::Occupied<'a, segments::raw::Held<S, L>>,
    right: &segments::raw::Occupied,
    nodes: [capacity::Count; N],
    total: segments::raw::Totals<K>,
) -> Result<slot::Vacant<'a, segments::raw::Held<S, L>>, segments::raw::Space> {
    let extra = nodes.first().copied().unwrap_or(capacity::Count::EMPTY);
    let output = place.pool();
    if let Err(space) = output.admit(extra, P::ROW) {
        origin.detach();
        return Err(space);
    }
    let (held, vacant) = origin.take();
    let (root, mut key) = held.into_parts();
    let input = segments::raw::Bound {
        root: &*root,
        state: *right,
    };
    let incoming = if const { N == 0 } {
        unsafe { input.detach(&mut key) }
    } else {
        unsafe {
            linked::raw::Reserve::new(&output.nodes, extra)
                .move_from(&root.nodes, input.detach(&mut key))
        }
    };
    drop(root);
    place.link::<FRONT>(target, incoming, total);
    Ok(vacant)
}

pub(super) unsafe fn absorb<'a, S, T: From<S>, L, K, const N: usize, const FRONT: bool>(
    target: &mut segments::raw::Held<T, K>,
    left: &segments::raw::Occupied,
    origin: slot::Occupied<'a, segments::raw::Held<S, L>>,
    right: &segments::raw::Occupied,
    nodes: [capacity::Count; N],
    total: segments::raw::Totals<K>,
) -> Result<slot::Vacant<'a, segments::raw::Held<S, L>>, segments::raw::Space> {
    let pool = &*target.root;
    let key = &mut target.key;
    match *left {
        segments::raw::Occupied::Single(index) => unsafe {
            let single = Single::new(index, pool);
            if const { N == 0 }
                && let segments::raw::Occupied::Multi(row) = *right
            {
                let (held, vacant) = origin.take();
                let (root, live) = held.into_parts();
                Multi::new(row, pool).link::<true>(key, single.detach(), total);
                *key = live;
                drop(root);
                return Ok(vacant);
            }
            try_existing::<_, _, _, _, _, N, FRONT>(single, key, origin, right, nodes, total)
        },
        segments::raw::Occupied::Multi(index) => unsafe {
            try_existing::<_, _, _, _, _, N, FRONT>(
                Multi::new(index, pool),
                key,
                origin,
                right,
                nodes,
                total,
            )
        },
    }
}

pub(super) unsafe fn join_same<T, L>(
    target: &mut segments::raw::Held<T, L>,
    left: &segments::raw::Occupied,
    source: slot::Occupied<'_, segments::raw::Held<T, L>>,
    right: &segments::raw::Occupied,
    total: segments::raw::Totals<L>,
) -> Result<(), segments::raw::Space> {
    let _ = unsafe { absorb::<_, _, _, _, 0, false>(target, left, source, right, [], total) }?;
    Ok(())
}

pub(in crate::buffer::segments::raw) unsafe fn initial_pair<A, B, T: From<A> + From<B>, L>(
    root: &segments::raw::Header<T, L>,
    left: A,
    right: B,
    total: segments::raw::Totals<L>,
) -> segments::raw::Live {
    let first = unsafe { insert_one(root, left) };
    let last = unsafe { insert_one(root, right) };
    unsafe { publish(root, first, last, total) }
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
        drop(segments::raw::Detached(&root.nodes, row.get().links.head_raw()).drain());
        drop(row);
    } else {
        drop(unsafe { linked::raw::Live::detached(&root.nodes, index) });
    }
}

/// # Safety
/// The key exclusively owns the occupied partition and the value supplies
/// one disjoint node whose totals are added.
pub(super) unsafe fn append_one<S, T: From<S>, L: segments::raw::Logical, const FRONT: bool>(
    old: segments::raw::Bound<'_, T, L>,
    key: &mut impl From<segments::raw::Live>,
    value: slot::Occupied<'_, S>,
    added: segments::raw::Totals<L>,
) -> Result<Result<(), Short<L>>, total::Error>
where
    segments::raw::Totals<L>: for<'x> From<&'x T>,
{
    match old.state {
        segments::raw::Occupied::Single(index) => unsafe {
            Single::new(index, old.root).push::<S, FRONT>(key, value, added)
        },
        segments::raw::Occupied::Multi(index) => unsafe {
            Multi::new(index, old.root).push::<S, FRONT>(key, value, added)
        },
    }
}

pub(in crate::buffer::segments::raw) unsafe fn insert_one<S, T: From<S>, L>(
    output: &segments::raw::Header<T, L>,
    value: S,
) -> ends::Exclusive<linked::raw::Index> {
    let index =
        unsafe { linked::raw::Vacant::insert_one(&output.nodes, T::from(value)).into_index() };
    unsafe { Single::new(index, output) }.detach()
}

pub(in crate::buffer::segments::raw) unsafe fn move_owner<S, T: From<S>, L, K>(
    target: &segments::raw::Header<T, K>,
    origin: segments::raw::Held<S, L>,
    key: &segments::raw::Occupied,
    count: NonZero<u32>,
) -> ends::Exclusive<linked::raw::Index> {
    let (root, mut live) = origin.into_parts();
    let bound = segments::raw::Bound {
        root: &*root,
        state: *key,
    };
    let nodes = capacity::Count::new(count.get());
    unsafe {
        linked::raw::Reserve::new(&target.nodes, nodes)
            .move_from(&root.nodes, bound.detach(&mut live))
    }
}
