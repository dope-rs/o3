use std::marker;

use crate::depot::{
    arena::pool::{self, recycle},
    capacity,
};

pub trait Context<'owner, T>: Sized + 'owner
where
    T: recycle::Recycle + 'owner,
{
    fn released(&self, result: T::Release);
}

/// Fixed pinned storage which returns each recycle result to its context.
#[repr(transparent)]
pub struct Store<T: recycle::Recycle, C> {
    store: recycle::Store<T, C>,
}

impl<T: recycle::Recycle, C> Store<T, C> {
    pub fn try_init(
        capacity: capacity::Count,
        context: C,
        seed: T::Seed,
    ) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            store: recycle::Store::try_with(capacity, context, || T::from_seed(seed))?,
        })
    }

    pub fn vacancy<'owner>(&'owner self) -> Option<pool::raw::Vacant<'owner, T, C, Notify<'owner>>>
    where
        T: 'owner,
        C: Context<'owner, T>,
    {
        pool::raw::Vacant::new(self.store.vacancies())
    }
}

pub struct Notify<'a>(marker::PhantomData<fn(&'a ()) -> &'a ()>);

/// A published pinned value whose mutable reservation has been consumed.
#[derive(Debug)]
pub struct Frozen;

// SAFETY: the policy is installed only for the initialized slots of this owner.
unsafe impl<'owner, T, C> pool::raw::Policy<T, C> for Notify<'owner>
where
    T: recycle::Recycle + 'owner,
    C: Context<'owner, T>,
{
    fn retire(mut entry: pool::raw::Terminal<'_, T, C>) {
        let result = T::recycle(entry.get_mut());
        entry.recycle().context.released(result);
    }
}

// SAFETY: the exclusive pinned reservation excludes every other lease of this slot.
unsafe impl<'owner, T, C> pool::raw::Mutable<T, C> for Notify<'owner>
where
    T: recycle::Recycle + 'owner,
    C: Context<'owner, T>,
{
}
