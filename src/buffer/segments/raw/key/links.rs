use crate::{
    buffer::{
        self,
        segments::{
            self,
            assembly::{self, total},
        },
    },
    depot::{
        arena::linked::{self, fifo::ends},
        capacity,
    },
    mem,
};
use std::{convert::Infallible, mem::MaybeUninit, num::NonZero, ptr};

pub(in crate::buffer::segments::raw) fn admit<T, L, const N: usize>(
    root: &segments::raw::Header<T, L>,
    nodes: [capacity::Count; N],
    row: Option<linked::raw::Index>,
    total: NonZero<u32>,
) -> Result<(), segments::raw::Space> {
    if const { N != 0 } {
        root.nodes
            .check(nodes[0])
            .map_err(segments::raw::Space::Nodes)?;
    }
    if total.get() > 1 && row.is_none() {
        root.rows
            .check(capacity::Count::new(1))
            .map_err(segments::raw::Space::Descriptors)?;
    }
    Ok(())
}

unsafe fn transfer<S, T: From<S>, L, K, const N: usize>(
    output: &segments::raw::Header<T, K>,
    input: &segments::raw::Header<S, L>,
    original: &segments::raw::Occupied,
    count: [capacity::Count; N],
    row: Option<linked::raw::Index>,
) -> ends::Exclusive<linked::raw::Index> {
    let links = unsafe { original.links(input) };
    let links = if const { N == 0 } {
        links
    } else {
        unsafe { linked::raw::Reserve::new(&output.nodes, count[0]).move_from(&input.nodes, links) }
    };
    if let Some(index) = original.row()
        && (N != 0 || row != Some(index))
    {
        drop(unsafe { linked::raw::Live::detached(&input.rows, index) });
    }
    links
}

pub(in crate::buffer::segments::raw) unsafe fn append_links<T, L, const FRONT: bool>(
    root: &segments::raw::Header<T, L>,
    target: &mut segments::raw::Key,
    old: Option<&segments::raw::Occupied>,
    incoming: ends::Exclusive<linked::raw::Index>,
    total: segments::raw::Totals<L>,
    row: Option<linked::raw::Index>,
) {
    let links = match old {
        None => incoming,
        Some(old) => {
            let prior = unsafe { old.links(root) };
            let (mut first, last) = if FRONT {
                (incoming, prior)
            } else {
                (prior, incoming)
            };
            unsafe { first.append_chain(&root.nodes, last) };
            first
        }
    };
    *target = unsafe { root.publish(links, total, row) };
}

/// # Safety
/// N is zero for an already shared root, or one for a distinct input and node count.
/// EDGE is zero for a retained root or one for its empty root field; keys are sole and disjoint.
pub(in crate::buffer::segments::raw) unsafe fn append<
    T,
    L: Copy,
    const N: usize,
    const EDGE: usize,
>(
    output: &segments::raw::Header<T, L>,
    target: &mut segments::raw::Key,
    left: Option<segments::raw::Occupied>,
    right: segments::raw::Occupied,
    origin: [(&segments::raw::Header<T, L>, capacity::Count); N],
    slot: [&mut MaybeUninit<mem::raw::Owner<segments::raw::Header<T, L>>>; EDGE],
    total: segments::raw::Totals<L>,
) -> Result<(), segments::Error> {
    let row = match left.as_ref().and_then(segments::raw::Occupied::row) {
        None if N == 0 => right.row(),
        row => row,
    };
    if const { N == 0 } {
        admit::<_, _, 0>(output, [], row, total.nodes)?;
    } else {
        admit::<_, _, 1>(output, [origin[0].1], row, total.nodes)?;
    }
    if const { EDGE != 0 } {
        slot[0].write(output.try_hold().map_err(segments::Error::Retain)?);
    }
    let incoming = if const { N == 0 } {
        unsafe { transfer::<_, _, _, _, 0>(output, output, &right, [], row) }
    } else {
        unsafe { transfer::<_, _, _, _, 1>(output, origin[0].0, &right, [origin[0].1], row) }
    };
    unsafe { append_links::<_, _, false>(output, target, left.as_ref(), incoming, total, row) };
    Ok(())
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
    target: &mut segments::raw::Key,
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
    admit(output, nodes, row, total.nodes)?;
    let incoming = unsafe { transfer::<_, _, _, _, N>(output, origin.get(), right, nodes, row) };
    drop(unsafe { ptr::read(origin) });
    unsafe { append_links::<_, _, FRONT>(output, target, Some(left), incoming, total, row) };
    Ok(())
}

pub(in crate::buffer::segments::raw) unsafe fn initial_pair<A, B, T: From<A> + From<B>, L>(
    root: &segments::raw::Header<T, L>,
    left: *mut A,
    right: *mut B,
    total: segments::raw::Totals<L>,
) -> segments::raw::Key {
    let first = unsafe {
        linked::raw::Vacant::insert_one(&root.nodes, T::from(ptr::read(left))).into_index()
    };
    let last = unsafe {
        linked::raw::Vacant::insert_one(&root.nodes, T::from(ptr::read(right))).into_index()
    };
    unsafe { root.nodes.set_next(first, last) };
    let links = unsafe { ends::Exclusive::from_ends(first, last) };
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
    target: &mut segments::raw::Key,
    source: &mut segments::raw::Data<'d, I, Infallible>,
) -> Result<(), segments::Error> {
    match &mut source.state {
        segments::raw::State::Contiguous { owner, .. } => {
            unsafe { insert_node(pool, target, owner) }?
        }
        segments::raw::State::Plain { root, key } => {
            let right = unsafe { key.occupied() };
            match target.state() {
                None if N == 0 => *target = unsafe { ptr::read(key) },
                left => {
                    let input = if const { N == 0 } { pool } else { root.get() };
                    let added = unsafe { input.totals(&right) };
                    let total = match &left {
                        None => added,
                        Some(left) => unsafe { pool.totals(left) }.try_join(added)?,
                    };
                    if const { N == 0 } {
                        unsafe {
                            append::<_, _, 0, 0>(pool, target, left, right, [], [], total)?;
                        }
                    } else {
                        unsafe {
                            append::<_, _, 1, 0>(
                                pool,
                                target,
                                left,
                                right,
                                [(input, capacity::Count::new(added.nodes.get()))],
                                [],
                                total,
                            )?;
                        }
                    }
                }
            }
            let original = unsafe { ptr::read(root) };
            drop(original);
            return Ok(());
        }
        segments::raw::State::Ranges { ranges, .. }
        | segments::raw::State::Ranged { ranges, .. } => match *ranges {},
    }
    Ok(())
}

pub(in crate::buffer::segments::raw) unsafe fn insert_node<'d>(
    pool: &segments::raw::Plain<'d>,
    key: &mut segments::raw::Key,
    owner: &mut segments::raw::Run<'d>,
) -> Result<(), segments::Error> {
    let Some(state) = key.state() else {
        let Some(node) = linked::raw::Vacant::try_new(&pool.nodes) else {
            return Err(segments::Error::SegmentCapacity(capacity::Shortage::ONE));
        };
        *key = segments::raw::Key::single(unsafe { node.insert(ptr::read(owner)).into_index() });
        return Ok(());
    };
    let prior = unsafe { pool.totals(&state) };
    let Some(nodes) = prior.nodes.checked_add(1) else {
        let error = total::Error::Count(assembly::Overflow {
            current: segments::Count::new(prior.nodes.get()),
            added: segments::Count::ONE,
        });
        return Err(error.into());
    };
    let Some(len) = prior.len.checked_add(owner.len().get()) else {
        let error = total::Error::Logical(assembly::Overflow {
            current: prior.len.get(),
            added: owner.len().get(),
        });
        return Err(error.into());
    };
    let resident = total::Error::resident(prior.resident, buffer::Residency::resident(owner))?;
    let totals = segments::raw::Totals {
        nodes,
        logical: (),
        len,
        resident,
    };
    if let Err(error) = pool.nodes.check(capacity::Count::new(1)) {
        return Err(segments::Error::SegmentCapacity(error));
    }
    match state {
        segments::raw::Occupied::Single(first) => {
            let Some(row) = linked::raw::Vacant::try_new(&pool.rows) else {
                return Err(segments::Error::ChainCapacity(capacity::Shortage::ONE));
            };
            let index = unsafe {
                linked::raw::Vacant::insert_one(&pool.nodes, ptr::read(owner)).into_index()
            };
            unsafe { pool.nodes.set_next(first, index) };
            let links = unsafe { ends::Exclusive::from_ends(first, index) };
            *key = segments::raw::Key::multi(unsafe {
                row.insert(segments::raw::Descriptor { links, totals })
                    .into_index()
            });
        }
        segments::raw::Occupied::Multi(row) => {
            let index = unsafe {
                linked::raw::Vacant::insert_one(&pool.nodes, ptr::read(owner)).into_index()
            };
            let row = unsafe { &mut *pool.rows.value_ptr(row) };
            unsafe { row.links.append_end(&pool.nodes, index) };
            row.totals = totals;
        }
    }
    Ok(())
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
        transfer(
            target,
            root.get(),
            key,
            [capacity::Count::new(count.get())],
            None,
        )
    };
    drop(unsafe { ptr::read(root) });
    links
}
