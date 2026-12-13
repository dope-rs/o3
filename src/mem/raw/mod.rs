use std::{cell, marker::PhantomData, ops, ptr};

use crate::{
    base::{
        cell::region::{Identity, Seed},
        marker::ThreadBound,
        num,
    },
    mem::{
        rc,
        slot::{Occupied, Tagged},
    },
};

mod account;
mod amount;
mod convert;
mod owner;
mod storage;

pub(crate) use account::Account;
pub use amount::Amount;
pub use convert::Convert;
pub use owner::Owner;
pub(in crate::mem) use storage::Selected;
pub use storage::Storage;

pub struct Cohort<'id>(Identity<'id>);

#[repr(transparent)]
pub struct Member<'id, T>(Storage<T, Identity<'id>>);

#[derive(Clone, Copy)]
pub struct Members<'a, 'id>(PhantomData<&'a Cohort<'id>>);

pub struct Survivors<'id>(PhantomData<Identity<'id>>);

type Entry<'a, T, M> = (Occupied<'a, T, (), Tagged>, M);

impl<'id> Cohort<'id> {
    pub const fn new(seed: Seed<'id>) -> Self {
        Self(seed.token().proof())
    }

    pub const fn member<T>(&self, value: T) -> Member<'id, T> {
        Member(Storage::filled(value, self.0))
    }

    pub const fn members(&self) -> Members<'_, 'id> {
        Members(PhantomData)
    }

    pub fn retain<'a, T: 'a, M, E>(
        self,
        entries: impl Iterator<Item = (&'a mut Member<'id, T>, M)>,
        mut keep: impl FnMut(&T, M) -> Result<(), E>,
    ) -> Result<Self, (Survivors<'id>, E)>
    where
        'id: 'a,
    {
        let id = self.0;
        let mut first = None;
        for (entry, metadata) in self.entries(entries) {
            if let Err(error) = keep(entry.get(), metadata) {
                entry.clear();
                first.get_or_insert(error);
            }
        }
        match first {
            Some(error) => Err((Survivors(PhantomData), error)),
            None => Ok(Self(id)),
        }
    }

    pub fn entries<'a, T: 'a, M>(
        self,
        entries: impl Iterator<Item = (&'a mut Member<'id, T>, M)>,
    ) -> impl Iterator<Item = Entry<'a, T, M>>
    where
        'id: 'a,
    {
        entries.map(|(member, metadata)| (unsafe { member.0.occupy() }, metadata))
    }
}

impl<'id> Members<'_, 'id> {
    pub fn get<'a, T>(self, member: &'a Member<'id, T>) -> &'a T {
        unsafe { member.0.project() }
    }
}

impl<'id> Survivors<'id> {
    pub fn entries<'a, T: 'a, M>(
        self,
        entries: impl Iterator<Item = (&'a mut Member<'id, T>, M)>,
    ) -> impl Iterator<Item = Entry<'a, T, M>>
    where
        'id: 'a,
    {
        entries.filter_map(|(member, metadata)| Some((member.0.occupied()?, metadata)))
    }
}

const _: () = {
    assert!(size_of::<Cohort<'static>>() == 0);
    assert!(size_of::<Members<'static, 'static>>() == 0);
    assert!(size_of::<Survivors<'static>>() == 0);
    assert!(size_of::<Member<'static, &u8>>() == size_of::<&u8>());
};

/// Embedded thread-local count; only its nominal owner can transition it.
#[derive(Debug)]
#[repr(transparent)]
pub struct Count<W: Word = u32> {
    value: cell::Cell<W>,
    thread: ThreadBound,
}

impl<W: Word> Count<W> {
    pub const fn empty() -> Self {
        Self {
            value: cell::Cell::new(W::ZERO),
            thread: ThreadBound::NEW,
        }
    }

    pub const fn one() -> Self {
        Self {
            value: cell::Cell::new(W::ONE),
            thread: ThreadBound::NEW,
        }
    }
}

const _: () = assert!(size_of::<Count>() == size_of::<u32>());

/// One nominal owner domain projected onto its embedded local count.
/// # Safety
/// The returned count must remain the exact count for every edge operation.
pub unsafe trait Edge<W: Word = u32> {
    fn count(&self) -> &crate::mem::raw::Count<W>;

    #[inline]
    fn is_empty(&self) -> bool {
        self.count().value.get() == W::ZERO
    }

    #[inline]
    fn is_unique(&self) -> bool {
        self.count().value.get() == W::ONE
    }

    /// Starts the first live owner with one store.
    /// # Safety
    /// The caller exclusively owns this empty domain until publication.
    #[inline]
    unsafe fn activate(&self) {
        self.count().value.set(W::ONE);
    }

    /// Publishes exactly two live edges.
    /// # Safety
    /// Consume exclusive ownership of the empty domain or its only live edge.
    unsafe fn start_pair(&self) {
        self.count().value.set(W::TWO);
    }

    /// Transfers the sole counted edge into exclusive uncounted ownership.
    /// # Safety
    /// The caller consumes the unique live edge before exposing its replacement.
    unsafe fn retire(&self) {
        self.count().value.set(W::ZERO);
    }

    /// # Safety
    /// Retain this initialized nonzero domain without releasing edges during the call.
    /// Success transfers one new edge; exhaustion leaves the count unchanged.
    #[inline]
    unsafe fn try_retain(&self) -> Result<(), rc::Error> {
        let count = self.count();
        let current = count.value.get();
        count
            .value
            .set(current.checked_add(W::ONE).ok_or(rc::Error::Exhausted)?);
        Ok(())
    }

    /// Consumes exactly one live owner edge and stores the resulting count.
    /// # Safety
    /// The caller owns one edge and retires `Last` before reuse.
    #[inline]
    unsafe fn release(&self) -> rc::Release {
        let count = self.count();
        let next = count.value.get() - W::ONE;
        let release = if next == W::ZERO {
            rc::Release::Last
        } else {
            rc::Release::Shared
        };
        count.value.set(next);
        release
    }
}

/// # Safety
/// Safe target access preserves its exact count and allocation until all edges end.
/// Finalization consumes ownership once; empty domains cannot be reused during it.
pub unsafe trait Target<W: Word = u32>: crate::mem::raw::Edge<W> + Sized {
    /// # Safety
    /// `pointer` owns the exact initialized allocation after its last counted
    /// edge ended. Its count is zero and no outstanding borrow can access it.
    unsafe fn destroy(pointer: ptr::NonNull<Self>);
}

/// Representable arithmetic is exact.
/// `checked_add` rejects overflow; `sub_or_zero` clamps negative differences to zero.
pub trait Word: num::raw::Word + Ord + ops::Add<Output = Self> + ops::Sub<Output = Self> {
    const ONE: Self;
    const TWO: Self;

    fn checked_add(self, other: Self) -> Option<Self>;

    fn sub_or_zero(self, other: Self) -> Self;
}

impl Word for u32 {
    const ONE: Self = 1;
    const TWO: Self = 2;

    fn checked_add(self, other: Self) -> Option<Self> {
        self.checked_add(other)
    }

    fn sub_or_zero(self, other: Self) -> Self {
        self.saturating_sub(other)
    }
}

impl Word for usize {
    const ONE: Self = 1;
    const TWO: Self = 2;

    fn checked_add(self, other: Self) -> Option<Self> {
        self.checked_add(other)
    }

    fn sub_or_zero(self, other: Self) -> Self {
        self.saturating_sub(other)
    }
}

pub enum Batch {}
