use crate::{
    buffer::segments,
    depot::{
        arena::linked::{self, fifo::ends},
        capacity,
    },
    mem,
};
use std::{
    convert::Infallible,
    mem::{MaybeUninit, replace},
    num::NonZero,
    ptr,
};

unsafe fn transfer<S, T: From<S>, L, K, const N: usize>(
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

pub(in crate::buffer::segments::raw) unsafe fn append_links<T, L, const FRONT: bool>(
    root: &segments::raw::Header<T, L>,
    target: &mut segments::raw::Key,
    old: Option<&segments::raw::Occupied>,
    incoming: ends::Exclusive<linked::raw::Index>,
    total: segments::raw::Totals<L>,
    row: Option<linked::raw::Index>,
) {
    let links = match old {
        None if total.nodes.get() == 1 => {
            *target = segments::raw::Key::single(incoming.head_raw());
            return;
        }
        None => incoming,
        Some(segments::raw::Occupied::Single(index)) => {
            let prior = unsafe { ends::Exclusive::from_ends(*index, *index) };
            let (mut first, last) = if FRONT {
                (incoming, prior)
            } else {
                (prior, incoming)
            };
            unsafe { first.append_chain(&root.nodes, last) };
            first
        }
        Some(segments::raw::Occupied::Multi(index)) => {
            // SAFETY: this target retains its original descriptor exclusively.
            let entry = unsafe { &mut *root.rows.value_ptr(*index) };
            let last = if FRONT {
                replace(&mut entry.links, incoming)
            } else {
                incoming
            };
            unsafe { entry.links.append_chain(&root.nodes, last) };
            entry.totals = total;
            return;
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
    let (input, nodes) = origin
        .first()
        .copied()
        .unwrap_or((output, capacity::Count::EMPTY));
    output.admit(nodes, row.is_none() && total.nodes.get() > 1)?;
    if const { EDGE != 0 } {
        slot[0].write(output.try_hold().map_err(segments::Error::Retain)?);
    }
    let incoming = unsafe { transfer::<_, _, _, _, N>(output, input, &right, nodes, row) };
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
    let extra = nodes.first().copied().unwrap_or(capacity::Count::EMPTY);
    output.admit(extra, row.is_none())?;
    let incoming = unsafe { transfer::<_, _, _, _, N>(output, origin.get(), right, extra, row) };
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
    target: &mut segments::raw::Key,
    source: &mut segments::raw::Data<'d, I, Infallible>,
) -> Result<(), segments::Error> {
    match &mut source.state {
        segments::raw::State::Contiguous { owner, .. } => {
            unsafe { insert_node(pool, target, owner) }?
        }
        segments::raw::State::Plain { root, key } => {
            match target.state() {
                None if N == 0 => *target = unsafe { ptr::read(key) },
                left => {
                    let right = unsafe { key.occupied() };
                    let input = if const { N == 0 } { pool } else { root.get() };
                    let added = unsafe { input.totals(&right) };
                    let total = match &left {
                        None => added,
                        Some(left) => unsafe { pool.totals(left) }.try_join(added)?,
                    };
                    unsafe {
                        append::<_, _, N, 0>(
                            pool,
                            target,
                            left,
                            right,
                            [(input, capacity::Count::new(added.nodes.get())); N],
                            [],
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
    let total = unsafe { pool.totals(&state) }.try_join(segments::raw::Totals::from(&*owner))?;
    unsafe { append_one::<_, _, _, false>(pool, key, &state, owner, total) }?;
    Ok(())
}

/// # Safety
/// The key exclusively owns the occupied partition and the value supplies
/// one disjoint node. Total is the checked sum in the resulting order.
pub(super) unsafe fn append_one<S, T: From<S>, L, const FRONT: bool>(
    root: &segments::raw::Header<T, L>,
    key: &mut segments::raw::Key,
    old: &segments::raw::Occupied,
    value: *mut S,
    total: segments::raw::Totals<L>,
) -> Result<(), segments::raw::Space> {
    let row = old.row();
    root.admit(capacity::Count::new(1), row.is_none())?;
    let incoming = unsafe { insert_one(root, value) };
    unsafe { append_links::<_, _, FRONT>(root, key, Some(old), incoming, total, row) };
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
        transfer::<_, _, _, _, 1>(
            target,
            root.get(),
            key,
            capacity::Count::new(count.get()),
            None,
        )
    };
    drop(unsafe { ptr::read(root) });
    links
}
