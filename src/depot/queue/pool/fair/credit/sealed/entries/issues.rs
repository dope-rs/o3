use crate::depot::queue::pool::fair::{
    self,
    credit::sealed::entries::peers::{Available, Peers},
};
use std::{marker::PhantomData, num::NonZero};

use crate::{
    alloc,
    depot::{
        self,
        arena::slab::{self, key},
        capacity,
        index::{Initialized, Unborrowed},
        queue::{
            links,
            pool::{
                self,
                fair::credit::{
                    self,
                    sealed::{
                        entries::{
                            Denied, Gate, Header, Index, Issuer, Lane, Member, Oversized, Store,
                            groups::{Grant, Group},
                        },
                        payload,
                    },
                },
            },
        },
    },
};

pub struct Backing<'d, T, H, I = ()> {
    slots: PhantomData<Store<T>>,
    residents: credit::Residents<Header<'d, H>>,
    items: I,
}

pub struct Installed<'d, P, T, H, I = ()> {
    pub(super) items: I,
    pub(super) slots: Store<T>,
    pub(super) residents: credit::Residents<Header<'d, H>>,
    scope: links::raw::Scope<'d, P>,
}

pub struct Route<'p, 'd, P, T, H, I = ()> {
    pub(super) owner: &'p Installed<'d, P, T, H, I>,
    pub(super) index: links::Index,
}

impl<P, T, H, I> Copy for Route<'_, '_, P, T, H, I> {}

impl<P, T, H, I> Clone for Route<'_, '_, P, T, H, I> {
    fn clone(&self) -> Self {
        *self
    }
}

pub struct Admitted<'p, 'd, P, T, H, const N: usize, I = ()> {
    route: Route<'p, 'd, P, T, H, I>,
    amount: Group<N>,
}

pub(super) unsafe fn ordinal(handle: key::Handle) -> Index {
    unsafe { depot::raw::Compact::from_raw(handle.index()) }
}

impl<'d, P, T, H, I> Installed<'d, P, T, H, I> {
    pub fn header(&self) -> &Header<'d, H> {
        self.residents.header()
    }

    pub fn route(&self, key: links::raw::Key<'d, P>) -> Route<'_, 'd, P, T, H, I> {
        Route {
            owner: self,
            index: key.index(),
        }
    }
}

impl<'p, 'd, P, T, H, I> Route<'p, 'd, P, T, H, I> {
    pub fn installed(&self) -> &'p Installed<'d, P, T, H, I> {
        self.owner
    }
    pub fn index(&self) -> links::Index {
        self.index
    }
    pub fn key(&self) -> links::raw::Key<'d, P> {
        unsafe { self.owner.scope.key(self.index) }
    }
    pub(in crate::depot::queue::pool::fair::credit::sealed) fn balance(
        &self,
    ) -> (&'p payload::Payloads, &'p payload::Account, &'p H) {
        unsafe { self.owner.header().balance(self.index) }
    }
    pub fn data(&self) -> &'p H {
        self.balance().2
    }
}

impl<'d, T, H: Default, V, A: credit::Packed, const ONE: bool>
    Backing<'d, T, H, credit::Items<V, A, ONE>>
{
    pub fn try_items(
        plan: pool::Plan<NonZero<u32>>,
        payloads: payload::Payloads,
    ) -> Result<Self, alloc::Error> {
        let items = credit::Items::try_new(&payloads, plan.slots.get(), plan.lanes.get() as usize)?;
        if plan.slots.raw() > u32::MAX / 2 {
            return Err(alloc::Error::Overflow);
        }
        let count = plan.slots.nonzero().ok_or(alloc::Error::Overflow)?;
        let header = Header::try_new(plan, payloads)?;
        Ok(Self {
            residents: credit::Residents::try_new(count, header)?,
            slots: PhantomData,
            items,
        })
    }
}

impl<'d, T, H, I> Backing<'d, T, H, I> {
    pub fn bind<P>(
        self,
        _: &Gate<'d, 1>,
        scope: links::raw::Scope<'d, P>,
    ) -> Result<Installed<'d, P, T, H, I>, alloc::Error> {
        if scope.capacity() != *self.residents.header().rows.extent() {
            return Err(alloc::Error::Overflow);
        }
        Ok(Installed {
            slots: slab::Store::try_new(capacity::Count::new(self.residents.extent().get()))?,
            residents: self.residents,
            items: self.items,
            scope,
        })
    }
}

impl<'d, P, T, H, I> Installed<'d, P, T, H, I> {
    pub fn capacity(&self) -> NonZero<u32> {
        self.scope.capacity()
    }
    pub fn is_exhausted(&self) -> bool {
        self.slots.remaining() == capacity::Count::EMPTY
    }
    pub fn inflight(&self) -> capacity::Count {
        capacity::Count::new(self.header().entries.get())
    }
    pub fn has_work(&self) -> bool {
        self.residents.has_work() || self.header().has_pending()
    }
    pub fn try_route(&self, index: usize) -> Option<Route<'_, 'd, P, T, H, I>> {
        Some(self.route(self.scope.get(index)?))
    }
    pub(super) unsafe fn key(&self, index: Index) -> credit::Key<'_, Header<'d, H>> {
        credit::Key::new(unsafe { depot::raw::Proof::initialized((&self.residents, index)) })
    }
    pub(super) unsafe fn member(&self, index: Index) -> *mut Member<T> {
        let live = unsafe {
            depot::raw::Proof::<_, Initialized<Self>>::initialized((&self.slots, index.into()))
        };
        depot::raw::Project::project(live)
    }
    pub(super) unsafe fn retire(&self, index: Index, lane: links::Index) {
        let live = unsafe {
            depot::raw::Proof::<_, Unborrowed<Self>>::unborrowed(&self.slots, index.into())
        };
        slab::raw::Retirement::from_live(live).discard();
        Lane {
            accounts: self.header(),
            index: lane,
        }
        .refund(Group::<0>::VALUE);
    }
}

impl<'p, 'd, P, T, H, I> Route<'p, 'd, P, T, H, I> {
    pub(super) fn lane(&self) -> Lane<'p, 'd, H> {
        Lane {
            accounts: self.owner.header(),
            index: self.index,
        }
    }

    pub fn admission(&self) -> Result<(), slab::Vacancy> {
        self.owner.slots.try_ready()?;
        self.lane()
            .try_acquire::<false>(1)
            .map_err(|_cause| slab::Vacancy::Full)
    }
    pub fn group<const N: usize>(&self) -> Result<Admitted<'p, 'd, P, T, H, N, I>, Oversized> {
        let amount = Group::admit(
            self.owner.slots.capacity(),
            self.owner.capacity().get() as usize,
        )?;
        Ok(Admitted {
            route: *self,
            amount,
        })
    }
}

impl<'p, 'd, P, T, H, const N: usize, I> Admitted<'p, 'd, P, T, H, N, I> {
    pub fn reserve<'g>(
        &self,
        gate: &'g mut Gate<'d, 1>,
    ) -> Result<Grant<'g, 'p, 'd, P, T, H, N, I>, Denied> {
        Grant::reserve(self.route, Issuer::new(gate), self.amount)
    }
}

impl<'d, P, T, H, I> Installed<'d, P, T, H, I> {
    pub fn pair<Q, S>(
        &self,
        queues: fair::Lanes<'d, Q, S>,
    ) -> Result<Peers<'d, P, Q, S>, NonZero<u32>> {
        let actual = queues.capacity();
        if actual != self.capacity() {
            return Err(actual);
        }
        Ok(Peers {
            queues,
            brand: PhantomData,
        })
    }

    pub fn try_ready<'p, 'g>(
        &'p self,
        gate: &'g mut Gate<'d, 1>,
    ) -> Result<Available<'g, 'p, 'd, P, T, H, I>, slab::Vacancy> {
        self.slots.try_ready()?;
        Ok(Available {
            owner: self,
            issue: Issuer::new(gate),
        })
    }
}

impl<P, T, H, I> Route<'_, '_, P, T, H, I> {
    pub fn cancel_wait(&self) {
        self.balance().1.clear();
    }

    pub fn activate(&self) {
        self.lane().activate();
    }
    pub fn deactivate(&self) {
        self.lane().deactivate();
    }
}
