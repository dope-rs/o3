use crate::{
    buffer::{self, segments, storage, write::consume},
    depot::{
        arena::linked::{self, fifo::ends},
        capacity,
    },
    mem::{self, Rejected},
};
use std::{
    convert::Infallible,
    mem::{ManuallyDrop, MaybeUninit, replace},
    num::NonZero,
    ptr,
};

mod chain;
mod links;
mod state;
use chain::{grow_converted, grow_inline, grow_pair, promote_inline};
use links::{append_input, append_one, initial_pair, insert_one, move_owner, try_existing};
pub(super) use state::State;

/// Portable tagged index for Empty, Single, and Multi states.
#[derive(Debug)]
#[repr(transparent)]
pub struct Key(usize);

/// A decoded key whose retained owner is known to be nonempty.
pub(super) enum Occupied {
    Single(linked::raw::Index),
    Multi(linked::raw::Index),
}
impl Occupied {
    /// # Safety
    /// This index names a live partition in the original root.
    pub(super) unsafe fn len(&self, root: &super::Plain<'_>) -> NonZero<usize> {
        match *self {
            Self::Single(index) => unsafe { root.nodes.value(index) }.len(),
            Self::Multi(index) => unsafe { root.rows.value(index) }.totals.len,
        }
    }

    pub(super) unsafe fn head<T, L>(&self, root: &super::Header<T, L>) -> linked::raw::Index {
        match *self {
            Occupied::Single(index) => index,
            Occupied::Multi(index) => unsafe { root.rows.value(index) }.links.head_raw(),
        }
    }

    pub(super) fn row(&self) -> Option<linked::raw::Index> {
        match *self {
            Self::Single(_) => None,
            Self::Multi(index) => Some(index),
        }
    }
    pub(super) unsafe fn links<T, L>(
        &self,
        root: &super::Header<T, L>,
    ) -> ends::Exclusive<linked::raw::Index> {
        match *self {
            Self::Single(index) => unsafe { ends::Exclusive::from_ends(index, index) },
            Self::Multi(index) => unsafe { ptr::read(&root.rows.value(index).links) },
        }
    }
}

impl Key {
    const MULTI: usize = 1usize << (usize::BITS - 1);

    pub const EMPTY: Self = Self(0);

    pub const fn is_empty(&self) -> bool {
        self.0 == 0
    }

    pub(super) const fn state(&self) -> Option<Occupied> {
        if self.0 == 0 {
            return None;
        }
        // SAFETY: the empty key was excluded above.
        Some(unsafe { self.occupied() })
    }

    /// # Safety
    /// This key retains a live single node or multi row, never Empty.
    pub(super) const unsafe fn occupied(&self) -> Occupied {
        let index = unsafe { self.index() };
        if self.0 & Self::MULTI == 0 {
            Occupied::Single(index)
        } else {
            Occupied::Multi(index)
        }
    }

    pub(super) fn single(index: linked::raw::Index) -> Self {
        let value = index.raw() as usize + 1;
        Self(value)
    }

    pub(super) fn multi(index: linked::raw::Index) -> Self {
        let value = index.raw() as usize + 1;
        Self(Self::MULTI | value)
    }

    /// # Safety
    /// This key is nonempty, so its encoded index is positive.
    pub(super) const unsafe fn index(&self) -> linked::raw::Index {
        linked::raw::Index::new(((self.0 & !Self::MULTI) - 1) as u32)
    }

    pub(super) unsafe fn join<'d>(
        &mut self,
        root: &super::Plain<'d>,
        left: Occupied,
        right: Occupied,
    ) -> Result<(), segments::Error> {
        // SAFETY: both occupied keys were read from distinct partitions of this pool.
        unsafe {
            let total = root.totals(&left).try_join(root.totals(&right))?;
            links::append::<_, _, 0, 0>(root, self, Some(left), right, [], [], total)
        }
    }

    /// # Safety
    /// target and source's pooled key are sole, disjoint, and unborrowed.
    /// N is zero for the same root and one for a distinct source root.
    pub unsafe fn try_append<'d, const N: usize, I: Copy>(
        &mut self,
        root: &super::Plain<'d>,
        source: super::Data<'d, I, Infallible>,
    ) -> Result<(), Rejected<super::Data<'d, I, Infallible>, segments::Error>> {
        let target = self;
        let mut source = ManuallyDrop::new(source);
        match unsafe { links::append_input::<N, I>(root, target, &mut source) } {
            Ok(()) => Ok(()),
            Err(error) => Err(Rejected::new(ManuallyDrop::into_inner(source), error)),
        }
    }

    /// # Safety
    /// key exclusively owns its live partition in this root; no node loans remain.
    pub unsafe fn try_insert<'d>(
        &mut self,
        pool: &super::Plain<'d>,
        owner: super::Run<'d>,
    ) -> Result<(), Rejected<super::Run<'d>, segments::Error>> {
        let key = self;
        let mut owner = ManuallyDrop::new(owner);
        match unsafe { links::insert_node(pool, key, &mut owner) } {
            Ok(()) => Ok(()),
            Err(error) => Err(Rejected::new(ManuallyDrop::into_inner(owner), error)),
        }
    }

    /// # Safety
    /// key solely owns this root's partition and no node loans remain.
    pub unsafe fn try_take<'d>(
        &mut self,
        pool: &super::Plain<'d>,
        amount: usize,
    ) -> Result<Option<super::Data<'d, (), Infallible>>, segments::Error> {
        let key = self;
        let Some(amount) = NonZero::new(amount) else {
            return Ok(None);
        };
        let old = key
            .state()
            .ok_or(segments::Error::Boundary(consume::Error::empty(amount)))?;
        let whole = unsafe { old.len(pool) }.get();
        consume::Error::check(amount.get(), whole).map_err(segments::Error::Boundary)?;
        if amount.get() == whole {
            let state = match old {
                Occupied::Single(index) => {
                    let owner = unsafe { pool.nodes.take::<_, true>(index) };
                    *key = Key::EMPTY;
                    super::State::Contiguous { owner, inline: () }
                }
                Occupied::Multi(_) => {
                    let root = pool.try_hold().map_err(segments::Error::Retain)?;
                    let key = replace(key, Key::EMPTY);
                    super::State::Plain { root, key }
                }
            };
            return Ok(Some(super::Data { state }));
        }
        let (selected, []) = unsafe { super::Selection::new::<0>(pool, old, amount) };
        let cut = selected.boundary.map(super::Boundary::retain).transpose()?;
        if selected.prefix.total.nodes.get() == 1 {
            let owner = match cut {
                Some(split) => split.take(),
                None => unsafe { pool.nodes.take::<_, true>(selected.prefix.first) },
            };
            unsafe { selected.prefix.suffix(pool, key, None) };
            return Ok(Some(super::Data {
                state: super::State::Contiguous { owner, inline: () },
            }));
        }
        let root = pool.try_hold().map_err(segments::Error::Retain)?;
        let donor = (selected.prefix.rest.get() == 1).then_some(selected.prefix.row);
        pool.admit(
            capacity::Count::new(u32::from(cut.is_some())),
            donor.is_none(),
        )?;
        let split = unsafe { super::Split::insert(cut, pool) };
        let key = unsafe { selected.prefix.partition(pool, key, split, donor) };
        Ok(Some(super::Data {
            state: super::State::Plain { root, key },
        }))
    }

    /// # Safety
    /// This key solely owns its partition in the supplied root, with no outstanding loans.
    pub unsafe fn try_consume<'d>(
        &mut self,
        pool: &super::Plain<'d>,
        amount: usize,
    ) -> Result<(), consume::Error> {
        let Some(amount) = NonZero::new(amount) else {
            return Ok(());
        };
        let key = self.state().ok_or(consume::Error::empty(amount))?;
        let whole = unsafe { key.len(pool) }.get();
        consume::Error::check(amount.get(), whole)?;
        unsafe { self.retire(pool, key, amount, whole, []) };
        Ok(())
    }

    /// # Safety
    /// The decoded key is the sole unchanged partition with 0 < amount <= its exact length.
    /// Each destination is disjoint from the partition and writable for amount bytes.
    pub(super) unsafe fn retire<'d, const N: usize>(
        &mut self,
        pool: &super::Plain<'d>,
        key: Occupied,
        amount: NonZero<usize>,
        whole: usize,
        output: [*mut u8; N],
    ) {
        let kept = whole - amount.get();
        let index = match key {
            Occupied::Single(index) => {
                let owner = unsafe { &mut *pool.nodes.value_ptr(index) };
                unsafe { copy(output, 0, owner, amount.get()) };
                if kept == 0 {
                    *self = Key::EMPTY;
                    drop(unsafe { linked::raw::Live::detached(&pool.nodes, index) });
                } else {
                    unsafe { storage::raw::consume(owner, amount) };
                }
                return;
            }
            Occupied::Multi(index) => index,
        };
        let row = unsafe { &mut *pool.rows.value_ptr(index) };
        let mut head = row.links.head_raw();
        let Some(kept) = NonZero::new(kept) else {
            *self = Key::EMPTY;
            unsafe { drain_before(pool, head, linked::raw::Index::NONE, output) };
            drop(unsafe { linked::raw::Live::detached(&pool.rows, index) });
            return;
        };
        let mut owner = unsafe { &mut *pool.nodes.value_ptr(head) };
        let mut len = owner.len().get();
        if amount.get() < len {
            unsafe {
                copy(output, 0, owner, amount.get());
                storage::raw::consume(owner, amount);
            }
            row.totals.len = kept;
            return;
        }
        let tail = row.links.tail_raw();
        let last = unsafe { &mut *pool.nodes.value_ptr(tail) };
        let last_len = last.len().get();
        if let Some(part) = last_len.checked_sub(kept.get()) {
            if let Some(part) = NonZero::new(part) {
                unsafe {
                    copy(output, whole - last_len, last, part.get());
                    storage::raw::consume(last, part);
                }
            }
            *self = Key::single(tail);
            drop(unsafe { linked::raw::Live::detached(&pool.rows, index) });
            unsafe { drain_before(pool, head, tail, output) };
            return;
        }
        let mut offset = 0;
        let mut removed = 0;
        let mut released = 0;
        loop {
            let left = amount.get() - offset;
            unsafe { copy(output, offset, owner, left.min(len)) };
            if left < len {
                unsafe { storage::raw::consume(owner, NonZero::new_unchecked(left)) };
                break;
            }
            let next = unsafe { pool.nodes.next(head) };
            released += buffer::Residency::resident(owner);
            removed += 1;
            drop(unsafe { linked::raw::Live::detached(&pool.nodes, replace(&mut head, next)) });
            if left == len {
                break;
            }
            offset += len;
            owner = unsafe { &mut *pool.nodes.value_ptr(head) };
            len = owner.len().get();
        }
        // SAFETY: the suffix exceeds the last node's extent, so at least two nodes remain.
        row.links = unsafe { ends::Exclusive::from_ends(head, tail) };
        row.totals.nodes = unsafe { NonZero::new_unchecked(row.totals.nodes.get() - removed) };
        row.totals.len = kept;
        row.totals.resident -= released;
    }

    /// # Safety
    /// key solely owns this root's partition, with no outstanding node loans.
    pub unsafe fn pop<'d>(&mut self, pool: &super::Plain<'d>) -> Option<super::Run<'d>> {
        let key = self;
        let original = key.state()?;
        let head = match original {
            Occupied::Single(index) => {
                *key = Key::EMPTY;
                index
            }
            Occupied::Multi(index) => {
                let row = unsafe { &mut *pool.rows.value_ptr(index) };
                let head = row.links.head_raw();
                if row.totals.nodes.get() == 2 {
                    *key = Key::single(row.links.tail_raw());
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

    /// # Safety
    /// The occupied source and sole keys match distinct roots. A supplied prefix is proper.
    /// EDGE is zero for a retained root or one for an empty target and disjoint uninitialized edge.
    pub(super) unsafe fn try_move<'d, const EDGE: usize>(
        &mut self,
        pool: &super::Plain<'d>,
        origin: (&super::Plain<'d>, &mut Key, Occupied),
        prefix: Option<NonZero<usize>>,
        slot: [&mut MaybeUninit<mem::raw::Owner<super::Plain<'d>>>; EDGE],
    ) -> Result<(), segments::Error> {
        let target = self;
        let left = target.state();
        let (input, source, right) = origin;
        let Some(amount) = prefix else {
            let added = unsafe { input.totals(&right) };
            let total = match &left {
                None => added,
                Some(left) => unsafe { pool.totals(left) }.try_join(added)?,
            };
            unsafe {
                links::append::<_, _, 1, EDGE>(
                    pool,
                    target,
                    left,
                    right,
                    [(input, capacity::Count::new(added.nodes.get()))],
                    slot,
                    total,
                )
            }?;
            *source = Key::EMPTY;
            return Ok(());
        };
        let (selected, []) = unsafe { super::Selection::new::<0>(input, right, amount) };
        let cut = selected.boundary.map(super::Boundary::retain).transpose()?;
        let total = match &left {
            None => selected.prefix.total,
            Some(left) => unsafe { pool.totals(left) }.try_join(selected.prefix.total)?,
        };
        let donor = match left {
            Some(Occupied::Multi(index)) => Some(index),
            _ => None,
        };
        pool.admit(
            capacity::Count::new(selected.prefix.total.nodes.get()),
            donor.is_none() && total.nodes.get() > 1,
        )?;
        if const { EDGE != 0 } {
            slot[0].write(pool.try_hold().map_err(segments::Error::Retain)?);
        }
        let split = unsafe { super::Split::insert(cut, pool) };
        let moved = unsafe { selected.prefix.transfer(input, source, pool, split) };
        unsafe {
            links::append_links::<_, _, false>(pool, target, left.as_ref(), moved, total, donor)
        };
        Ok(())
    }

    /// # Safety
    /// key solely owns this unborrowed partition; root remains live through its return.
    /// Afterward the consumed key may only be overwritten or dropped.
    pub unsafe fn clear<T, L>(&self, root: &super::Header<T, L>) {
        match self.state() {
            None => {}
            Some(Occupied::Single(index)) => unsafe { links::clear::<false, _, _>(root, index) },
            Some(Occupied::Multi(index)) => unsafe { links::clear::<true, _, _>(root, index) },
        }
    }

    /// # Safety
    /// key is nonempty, sole in root, with no outstanding node or byte loans.
    pub unsafe fn into_data<'d>(
        self,
        root: mem::raw::Owner<super::Plain<'d>>,
    ) -> super::Data<'d, Infallible, Infallible> {
        super::Data {
            state: super::State::Plain { root, key: self },
        }
    }
}

unsafe fn copy<const N: usize>(
    output: [*mut u8; N],
    offset: usize,
    owner: &super::Run<'_>,
    amount: usize,
) {
    for dst in output {
        unsafe { ptr::copy_nonoverlapping(owner.as_ref().as_ptr(), dst.add(offset), amount) };
    }
}

unsafe fn drain_before<const N: usize>(
    pool: &super::Plain<'_>,
    mut head: linked::raw::Index,
    end: linked::raw::Index,
    output: [*mut u8; N],
) {
    let mut offset = 0;
    while head != end {
        let node = unsafe { linked::raw::Live::detached(&pool.nodes, head) };
        head = unsafe { pool.nodes.next(head) };
        let owner = node.get();
        let len = owner.len().get();
        unsafe { copy(output, offset, owner, len) };
        offset += len;
    }
}
