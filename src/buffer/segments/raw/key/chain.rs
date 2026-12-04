use crate::{
    buffer::segments::{self, assembly},
    depot::capacity,
    mem,
};
use std::{num::NonZero, ptr};

unsafe fn grow_fresh<S, T: From<S>, L, K, const FRONT: bool>(
    root: &mut mem::raw::Owner<segments::raw::Header<T, K>>,
    target: &mut segments::raw::Key,
    origin: &mut mem::raw::Owner<segments::raw::Header<S, L>>,
    left: &segments::raw::Occupied,
    right: &segments::raw::Occupied,
    counts: (NonZero<u32>, NonZero<u32>),
    total: segments::raw::Totals<K>,
    rejected: segments::raw::Space,
) -> Result<(), assembly::Error> {
    let current = if FRONT { counts.1 } else { counts.0 };
    let fresh = rejected.reserve::<T, K>(current.get(), total.nodes)?;
    let output = unsafe { &*ptr::from_ref(fresh.get()) };
    let (mut first, last) = if FRONT {
        (
            unsafe { super::move_owner(output, origin, right, counts.1) },
            unsafe { super::move_owner::<T, T, K, K>(output, root, left, counts.0) },
        )
    } else {
        (
            unsafe { super::move_owner::<T, T, K, K>(output, root, left, counts.0) },
            unsafe { super::move_owner(output, origin, right, counts.1) },
        )
    };
    unsafe { first.append_chain(&output.nodes, last) };
    *target = unsafe { output.publish(first, total, None) };
    unsafe { ptr::write(root, fresh) };
    Ok(())
}

struct Chain<'a, T, L> {
    root: &'a mut mem::raw::Owner<segments::raw::Header<T, L>>,
    key: &'a mut segments::raw::Key,
    held: segments::raw::Occupied,
}
impl<'a, T, L: Copy> Chain<'a, T, L> {
    unsafe fn new(
        root: &'a mut mem::raw::Owner<segments::raw::Header<T, L>>,
        key: &'a mut segments::raw::Key,
    ) -> Self {
        let held = unsafe { key.occupied() };
        Self { root, key, held }
    }
    unsafe fn absorb<const N: usize, const FRONT: bool>(
        &mut self,
        other: &mut Self,
        extra: [capacity::Count; N],
        total: segments::raw::Totals<L>,
    ) -> Result<(), segments::raw::Space> {
        let pool = unsafe { &*ptr::from_ref(self.root.get()) };
        unsafe {
            super::try_existing::<_, _, _, _, N, FRONT>(
                pool,
                self.key,
                other.root,
                &self.held,
                &other.held,
                extra,
                total,
            )
        }?;
        if FRONT {
            unsafe { ptr::write(other.root, ptr::read(self.root)) };
            *other.key = unsafe { ptr::read(self.key) };
        }
        Ok(())
    }
}
pub(in crate::buffer::segments::raw) unsafe fn grow_pair<T, L: segments::raw::Logical>(
    lroot: &mut mem::raw::Owner<segments::raw::Header<T, L>>,
    lk: &mut segments::raw::Key,
    rroot: &mut mem::raw::Owner<segments::raw::Header<T, L>>,
    rk: &mut segments::raw::Key,
) -> Result<(), assembly::Error>
where
    segments::raw::Totals<L>: for<'a> From<&'a T>,
{
    let mut left = unsafe { Chain::new(lroot, lk) };
    let mut right = unsafe { Chain::new(rroot, rk) };
    let prior = unsafe { left.root.get().totals(&left.held) };
    let added = unsafe { right.root.get().totals(&right.held) };
    let total = prior.try_join(added).map_err(assembly::Error::Total)?;
    let room_l = [capacity::Count::new(added.nodes.get())];
    let room_r = [capacity::Count::new(prior.nodes.get())];
    let result = if ptr::eq(left.root.get(), right.root.get()) {
        unsafe { left.absorb::<0, false>(&mut right, [], total) }
    } else if prior.nodes < added.nodes {
        if unsafe { right.absorb::<1, true>(&mut left, room_r, total) }.is_ok() {
            return Ok(());
        }
        unsafe { left.absorb::<1, false>(&mut right, room_l, total) }
    } else {
        if unsafe { left.absorb::<1, false>(&mut right, room_l, total) }.is_ok() {
            return Ok(());
        }
        unsafe { right.absorb::<1, true>(&mut left, room_r, total) }
    };
    let Err(rejected) = result else { return Ok(()) };
    unsafe {
        grow_fresh::<_, _, _, _, false>(
            left.root,
            left.key,
            right.root,
            &left.held,
            &right.held,
            (prior.nodes, added.nodes),
            total,
            rejected,
        )
    }
}

pub(in crate::buffer::segments::raw) unsafe fn grow_converted<'d, const FRONT: bool>(
    root: &mut mem::raw::Owner<segments::raw::Ranged<'d>>,
    target: &mut segments::raw::Key,
    origin: &mut mem::raw::Owner<segments::raw::Plain<'d>>,
    incoming: &segments::raw::Key,
) -> Result<(), assembly::Error> {
    let left = unsafe { target.occupied() };
    let right = unsafe { incoming.occupied() };
    let prior = unsafe { root.get().totals(&left) };
    let added = segments::raw::Totals::<NonZero<u32>>::from(unsafe { origin.get().totals(&right) });
    let total = if FRONT {
        added.try_join(prior)
    } else {
        prior.try_join(added)
    }
    .map_err(assembly::Error::Total)?;
    let counts = (prior.nodes, added.nodes);
    let output = unsafe { &*ptr::from_ref(root.get()) };
    let rejected = match unsafe {
        super::try_existing::<_, _, _, _, 1, FRONT>(
            output,
            target,
            origin,
            &left,
            &right,
            [capacity::Count::new(counts.1.get())],
            total,
        )
    } {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    unsafe {
        grow_fresh::<_, _, _, _, FRONT>(
            root, target, origin, &left, &right, counts, total, rejected,
        )
    }
}

pub(in crate::buffer::segments::raw) unsafe fn grow_inline<
    S,
    T: From<S>,
    L: segments::raw::Logical,
    const FRONT: bool,
>(
    root: &mut mem::raw::Owner<segments::raw::Header<T, L>>,
    key: &mut segments::raw::Key,
    value: &mut S,
) -> Result<(), assembly::Error>
where
    segments::raw::Totals<L>: for<'a> From<&'a T> + for<'a> From<&'a S>,
{
    let old = unsafe { key.occupied() };
    let input = unsafe { &*ptr::from_ref(root.get()) };
    let prior = unsafe { input.totals(&old) };
    let added = segments::raw::Totals::from(&*value);
    let total = if FRONT {
        added.try_join(prior)
    } else {
        prior.try_join(added)
    }
    .map_err(assembly::Error::Total)?;
    let before = prior.nodes;
    let row = old.row();
    let rejected = match super::admit::<_, _, 1>(input, [capacity::Count::new(1)], row, total.nodes)
    {
        Ok(()) => {
            let added = unsafe { super::insert_one(input, value) };
            unsafe {
                super::append_links::<_, _, FRONT>(input, key, Some(&old), added, total, row)
            };
            return Ok(());
        }
        Err(error) => error,
    };
    let current = if FRONT { 1 } else { before.get() };
    let fresh = rejected.reserve::<T, L>(current, total.nodes)?;
    let output = unsafe { &*ptr::from_ref(fresh.get()) };
    *key =
        unsafe { promote_inline::<T, S, T, L, L, FRONT>(output, root, &old, before, value, total) };
    unsafe { ptr::write(root, fresh) };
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
) -> segments::raw::Key {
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
