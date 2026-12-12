use crate::{
    buffer::segments::{self, assembly},
    depot::capacity,
    mem,
};
use std::{num::NonZero, ptr};

unsafe fn grow_fresh<S, T: From<S>, L, K, const FRONT: bool>(
    target: &mut Chain<'_, T, K>,
    origin: &mut mem::raw::Owner<segments::raw::Header<S, L>>,
    right: &segments::raw::Occupied,
    counts: (NonZero<u32>, NonZero<u32>),
    total: segments::raw::Totals<K>,
    rejected: segments::raw::Space,
) -> Result<(), assembly::Error> {
    let current = if FRONT { counts.1 } else { counts.0 };
    let fresh = rejected.reserve::<T, K>(current.get(), total.nodes)?;
    let output = unsafe { &*ptr::from_ref(&*fresh) };
    let root = &mut target.held.root;
    let (mut first, last) = if FRONT {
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
    unsafe { first.append_chain(&output.nodes, last) };
    target.held.key = unsafe { output.publish(first, total, None) };
    unsafe { ptr::write(&mut target.held.root, fresh) };
    Ok(())
}

struct Chain<'a, T, L> {
    held: &'a mut segments::raw::Held<T, L>,
    state: segments::raw::Occupied,
}

impl<'a, T, L> From<&'a mut segments::raw::Held<T, L>> for Chain<'a, T, L> {
    fn from(held: &'a mut segments::raw::Held<T, L>) -> Self {
        let state = held.key.decode();
        Self { held, state }
    }
}

impl<T, L: Copy> Chain<'_, T, L> {
    unsafe fn absorb<const N: usize, const FRONT: bool>(
        &mut self,
        other: &mut Self,
        extra: [capacity::Count; N],
        total: segments::raw::Totals<L>,
    ) -> Result<(), segments::raw::Space> {
        let pool = unsafe { &*ptr::from_ref(&*self.held.root) };
        unsafe {
            super::try_existing::<_, _, _, _, N, FRONT>(
                pool,
                &mut self.held.key,
                &mut other.held.root,
                &self.state,
                &other.state,
                extra,
                total,
            )
        }?;
        if FRONT {
            unsafe { ptr::write(&mut *other.held, ptr::read(&*self.held)) };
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
    let prior = segments::raw::Bound::from(&*left).totals();
    let added = segments::raw::Bound::from(&*right).totals();
    let mut left = Chain::from(left);
    let mut right = Chain::from(right);
    let total = prior.try_join(added).map_err(assembly::Error::Total)?;
    let room_l = [capacity::Count::new(added.nodes.get())];
    let room_r = [capacity::Count::new(prior.nodes.get())];
    let result = if ptr::eq(&*left.held.root, &*right.held.root) {
        unsafe { left.absorb::<0, false>(&mut right, [], total) }
    } else if prior.nodes < added.nodes {
        unsafe { right.absorb::<1, true>(&mut left, room_r, total) }
            .or_else(|_error| unsafe { left.absorb::<1, false>(&mut right, room_l, total) })
    } else {
        unsafe { left.absorb::<1, false>(&mut right, room_l, total) }
            .or_else(|_error| unsafe { right.absorb::<1, true>(&mut left, room_r, total) })
    };
    let Err(rejected) = result else { return Ok(()) };
    unsafe {
        grow_fresh::<_, _, _, _, false>(
            &mut left,
            &mut right.held.root,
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
    let prior = segments::raw::Bound::from(&*target).totals();
    let mut left = Chain::from(target);
    let total = if FRONT {
        added.try_join(prior)
    } else {
        prior.try_join(added)
    }
    .map_err(assembly::Error::Total)?;
    let counts = (prior.nodes, added.nodes);
    let output = unsafe { &*ptr::from_ref(&*left.held.root) };
    let rejected = match unsafe {
        super::try_existing::<_, _, _, _, 1, FRONT>(
            output,
            &mut left.held.key,
            &mut origin.root,
            &left.state,
            &right,
            [capacity::Count::new(counts.1.get())],
            total,
        )
    } {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    unsafe {
        grow_fresh::<_, _, _, _, FRONT>(&mut left, &mut origin.root, &right, counts, total, rejected)
    }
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
    let input = unsafe { &*ptr::from_ref(&*held.root) };
    match held.key.decode() {
        segments::raw::Occupied::Single(index) => unsafe {
            grow_place::<_, _, _, _, FRONT>(super::Single::new(index, input), held, value)
        },
        segments::raw::Occupied::Multi(index) => unsafe {
            grow_place::<_, _, _, _, FRONT>(super::Multi::new(index, input), held, value)
        },
    }
}

unsafe fn grow_place<
    P: super::Place<T, L>,
    S,
    T: From<S>,
    L: segments::raw::Logical,
    const FRONT: bool,
>(
    place: P,
    held: &mut segments::raw::Held<T, L>,
    value: &mut S,
) -> Result<(), assembly::Error>
where
    segments::raw::Totals<L>: for<'a> From<&'a T> + for<'a> From<&'a S>,
{
    let old = place.state();
    let added = segments::raw::Totals::from(&*value);
    let super::Short {
        space,
        before,
        total,
    } = match unsafe { place.push::<S, FRONT>(&mut held.key, value, added) }
        .map_err(assembly::Error::Total)?
    {
        Ok(()) => return Ok(()),
        Err(short) => short,
    };
    let current = if FRONT { 1 } else { before.get() };
    let fresh = space.reserve::<T, L>(current, total.nodes)?;
    let output = unsafe { &*ptr::from_ref(&*fresh) };
    held.key = unsafe {
        promote_inline::<T, S, T, L, L, FRONT>(output, &mut held.root, &old, before, value, total)
    };
    unsafe { ptr::write(&mut held.root, fresh) };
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
    origin: &mut mem::raw::Owner<segments::raw::Header<S, L>>,
    old: &segments::raw::Occupied,
    count: NonZero<u32>,
    value: *mut V,
    total: segments::raw::Totals<K>,
) -> segments::raw::Live {
    let (mut first, last) = if FRONT {
        (unsafe { super::insert_one(output, value) }, unsafe {
            super::move_owner(output, origin, old, count)
        })
    } else {
        (
            unsafe { super::move_owner(output, origin, old, count) },
            unsafe { super::insert_one(output, value) },
        )
    };
    unsafe { first.append_chain(&output.nodes, last) };
    unsafe { output.publish(first, total, None) }
}
