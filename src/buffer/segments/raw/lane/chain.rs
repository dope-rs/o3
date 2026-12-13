use crate::{
    buffer::segments::{self, assembly},
    depot::capacity,
    mem::slot,
};
use std::{num::NonZero, ptr};

unsafe fn grow_fresh<S, T: From<S>, L, K, const FRONT: bool>(
    target: &mut Chain<'_, T, K>,
    origin: &mut segments::raw::Held<S, L>,
    right: &segments::raw::Occupied,
    counts: (NonZero<u32>, NonZero<u32>),
    total: segments::raw::Totals<K>,
    rejected: segments::raw::Space,
) -> Result<(), assembly::Error> {
    let current = if FRONT { counts.1 } else { counts.0 };
    let fresh = rejected.reserve::<T, K>(current.get(), total.nodes)?;
    let output = &*fresh;
    let (root, place) = unsafe { slot::raw::Guard::occupied(target.held) }.take();
    let origin = unsafe { slot::raw::Guard::occupied(origin) }.into_inner();
    let (first, last) = if FRONT {
        (
            unsafe { super::move_owner(output, origin, right, counts.1) },
            unsafe { super::move_owner::<T, T, K, K>(output, root, &target.state, counts.0) },
        )
    } else {
        (
            unsafe { super::move_owner::<T, T, K, K>(output, root, &target.state, counts.0) },
            unsafe { super::move_owner(output, origin, right, counts.1) },
        )
    };
    let key = unsafe { super::publish(output, first, last, total) };
    place
        .insert(segments::raw::Held { root: fresh, key })
        .detach();
    Ok(())
}

struct Chain<'a, T, L> {
    held: &'a mut segments::raw::Held<T, L>,
    state: segments::raw::Occupied,
}

impl<T, L: Copy> Chain<'_, T, L> {
    unsafe fn absorb<const FRONT: bool>(
        &mut self,
        other: &mut Self,
        nodes: NonZero<u32>,
        total: segments::raw::Totals<L>,
    ) -> Result<(), segments::raw::Space> {
        let vacant = unsafe {
            super::absorb::<_, _, _, _, 1, FRONT>(
                self.held,
                &self.state,
                slot::raw::Guard::occupied(other.held),
                &other.state,
                [capacity::Count::new(nodes.get())],
                total,
            )
        }?;
        if FRONT {
            let winner = unsafe { slot::raw::Guard::occupied(self.held) }.into_inner();
            vacant.insert(winner).detach();
        }
        Ok(())
    }
}

pub(in crate::buffer::segments::raw) unsafe fn grow_pair<T, L: segments::raw::Logical>(
    left: &mut segments::raw::Held<T, L>,
    right: &mut segments::raw::Held<T, L>,
) -> Result<(), assembly::Error>
where
    segments::raw::Totals<L>: for<'a> From<&'a T>,
{
    let first = segments::raw::Bound::from(&*left);
    let prior = first.totals();
    let second = segments::raw::Bound::from(&*right);
    let added = second.totals();
    let total = prior.try_join(added).map_err(assembly::Error::Total)?;
    let mut left = Chain {
        state: first.state,
        held: left,
    };
    let mut right = Chain {
        state: second.state,
        held: right,
    };
    let result = if ptr::eq(&*left.held.root, &*right.held.root) {
        unsafe {
            super::join_same(
                left.held,
                &left.state,
                slot::raw::Guard::occupied(right.held),
                &right.state,
                total,
            )
        }
    } else if prior.nodes < added.nodes {
        unsafe { right.absorb::<true>(&mut left, prior.nodes, total) }
            .or_else(|_error| unsafe { left.absorb::<false>(&mut right, added.nodes, total) })
    } else {
        unsafe { left.absorb::<false>(&mut right, added.nodes, total) }
            .or_else(|_error| unsafe { right.absorb::<true>(&mut left, prior.nodes, total) })
    };
    let Err(rejected) = result else { return Ok(()) };
    unsafe {
        grow_fresh::<_, _, _, _, false>(
            &mut left,
            right.held,
            &right.state,
            (prior.nodes, added.nodes),
            total,
            rejected,
        )
    }
}

pub(in crate::buffer::segments::raw) unsafe fn grow_converted<'d, const FRONT: bool>(
    target: &mut segments::raw::Held<segments::raw::Part<'d>, NonZero<u32>>,
    origin: &mut segments::raw::Held<segments::raw::Run<'d>>,
) -> Result<(), assembly::Error> {
    let right = segments::raw::Bound::from(&*origin);
    let added = segments::raw::Totals::<NonZero<u32>>::from(right.totals());
    let right = right.state;
    let left = segments::raw::Bound::from(&*target);
    let prior = left.totals();
    let total = prior
        .try_ordered::<FRONT>(added)
        .map_err(assembly::Error::Total)?;
    let mut left = Chain {
        state: left.state,
        held: target,
    };
    let counts = (prior.nodes, added.nodes);
    let rejected = match unsafe {
        super::absorb::<_, _, _, _, 1, FRONT>(
            left.held,
            &left.state,
            slot::raw::Guard::occupied(origin),
            &right,
            [capacity::Count::new(counts.1.get())],
            total,
        )
    } {
        Ok(_) => return Ok(()),
        Err(error) => error,
    };
    unsafe { grow_fresh::<_, _, _, _, FRONT>(&mut left, origin, &right, counts, total, rejected) }
}

pub(in crate::buffer::segments::raw) unsafe fn grow_inline<
    S,
    T: From<S>,
    L: segments::raw::Logical,
    const FRONT: bool,
>(
    held: &mut segments::raw::Held<T, L>,
    value: &mut S,
) -> Result<(), assembly::Error>
where
    segments::raw::Totals<L>: for<'a> From<&'a T> + for<'a> From<&'a S>,
{
    let old = held.key.decode();
    let bound = super::Bound {
        root: &held.root,
        state: old,
    };
    let added = segments::raw::Totals::from(&*value);
    let item = unsafe { slot::raw::Guard::occupied(value) };
    let super::Short {
        space,
        before,
        total,
    } = match unsafe { super::append_one::<_, _, _, FRONT>(bound, &mut held.key, item, added) }
        .map_err(assembly::Error::Total)?
    {
        Ok(()) => return Ok(()),
        Err(short) => short,
    };
    let current = if FRONT { 1 } else { before.get() };
    let fresh = space.reserve::<T, L>(current, total.nodes)?;
    let output = &*fresh;
    let (prior, place) = unsafe { slot::raw::Guard::occupied(held) }.take();
    let key = unsafe {
        promote_inline::<T, S, T, L, L, FRONT>(output, prior, &old, before, value, total)
    };
    place
        .insert(segments::raw::Held { root: fresh, key })
        .detach();
    Ok(())
}

pub(in crate::buffer::segments::raw) unsafe fn promote_inline<
    S,
    V,
    T: From<S> + From<V>,
    L,
    K,
    const FRONT: bool,
>(
    output: &segments::raw::Header<T, K>,
    origin: segments::raw::Held<S, L>,
    old: &segments::raw::Occupied,
    count: NonZero<u32>,
    value: &mut V,
    total: segments::raw::Totals<K>,
) -> segments::raw::Live {
    let value = unsafe { slot::raw::Guard::occupied(value) }.into_inner();
    let (first, last) = if FRONT {
        (unsafe { super::insert_one(output, value) }, unsafe {
            super::move_owner(output, origin, old, count)
        })
    } else {
        (
            unsafe { super::move_owner(output, origin, old, count) },
            unsafe { super::insert_one(output, value) },
        )
    };
    unsafe { super::publish(output, first, last, total) }
}
