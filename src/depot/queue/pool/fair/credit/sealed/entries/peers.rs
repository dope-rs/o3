use crate::{
    depot::{
        self,
        arena::slab,
        queue::{
            Ring, links,
            pool::fair::{
                self,
                credit::sealed::entries::{
                    Denied, Gate, Issuer,
                    groups::{Grant, Group},
                    issues::{Installed, Route},
                },
            },
        },
    },
    mem::{self, credit::fair::Cause},
};
use std::marker::PhantomData;

type Selected<'q, 'd, A, Q, S> = Result<Option<(A, fair::raw::Permit<'q, 'd, Q, S>)>, Cause<usize>>;

pub struct Peers<'d, P, Q, S = ()> {
    pub(super) queues: fair::Lanes<'d, Q, S>,
    pub(super) brand: PhantomData<*mut (&'d (), P)>,
}

impl<'d, P, Q, S> Peers<'d, P, Q, S> {
    pub fn binding(&self, key: links::raw::Key<'d, P>) -> fair::raw::Binding<'_, 'd, Q, S> {
        let source = unsafe { depot::raw::Proof::physical(&self.queues, key.index().get()) };
        fair::raw::Binding::from_source(source)
    }
}

pub struct Available<'g, 'p, 'd, P, T, H, I = ()> {
    pub(super) owner: &'p Installed<'d, P, T, H, I>,
    pub(super) issue: Issuer<'g, 'd>,
}

pub struct Permission<'g, 'p, 'd, P, T, H, I = (), const APPROVED: bool = true> {
    route: Route<'p, 'd, P, T, H, I>,
    issue: Issuer<'g, 'd>,
}

impl<'g, 'p, 'd, P, T, H, I> Available<'g, 'p, 'd, P, T, H, I> {
    pub fn probe(
        self,
        key: links::raw::Key<'d, P>,
    ) -> Result<Permission<'g, 'p, 'd, P, T, H, I>, Self> {
        let route = self.owner.route(key);
        if route.lane().try_acquire::<false>(1).is_err() {
            return Err(self);
        }
        Ok(Permission {
            route,
            issue: self.issue,
        })
    }

    pub fn select<'q, Q, S>(
        self,
        peers: &'q Peers<'d, P, Q, S>,
    ) -> Selected<'q, 'd, Permission<'g, 'p, 'd, P, T, H, I>, Q, S> {
        let accounts = self.owner.header();
        let private = accounts.shared.get()[0] == 0;
        let head = &accounts.heads[usize::from(private)];
        let Some(first) = head.first() else {
            return Ok(None);
        };
        let mut index = first;
        loop {
            let route = Route {
                owner: self.owner,
                index,
            };
            let next = if private {
                links::raw::Cycle::next(Ring::<_, true, 1>(head, accounts, index))
            } else {
                links::raw::Cycle::next(Ring::<_, true, 0>(head, accounts, index))
            };
            match peers.binding(route.key()).reserve() {
                Ok(permit) => {
                    return Ok(Some((
                        Permission {
                            route,
                            issue: self.issue,
                        },
                        permit,
                    )));
                }
                Err(cause) if next == first => return Err(cause),
                Err(_) => index = next,
            }
        }
    }
}

impl<'g, 'p, 'd, P, T, H, I> Permission<'g, 'p, 'd, P, T, H, I, false> {
    pub fn new(route: Route<'p, 'd, P, T, H, I>, gate: &'g mut Gate<'d, 1>) -> Self {
        Self {
            route,
            issue: Issuer::new(gate),
        }
    }
}

impl<'g, 'p, 'd, P, T, H, I, const APPROVED: bool> Permission<'g, 'p, 'd, P, T, H, I, APPROVED> {
    pub fn key(&self) -> links::raw::Key<'d, P> {
        self.route.key()
    }
    pub fn try_commit(self) -> Result<Grant<'g, 'p, 'd, P, T, H, 0, I>, Denied> {
        if APPROVED {
            return Ok(Permission {
                route: self.route,
                issue: self.issue,
            }
            .commit());
        }
        Grant::reserve(self.route, self.issue, Group::VALUE)
    }
}

impl<'g, 'p, 'd, P, T, H, I> Permission<'g, 'p, 'd, P, T, H, I> {
    pub fn cancel(self) -> Available<'g, 'p, 'd, P, T, H, I> {
        Available {
            owner: self.route.owner,
            issue: self.issue,
        }
    }
    pub fn commit(self) -> Grant<'g, 'p, 'd, P, T, H, 0, I> {
        let lane = self.route.lane();
        let accounts = lane.accounts;
        unsafe { mem::raw::Amount::acquire([1], &lane.row().held, &accounts.shared, &[1]) };
        lane.enter(accounts.entries.get(), Group::<0>::VALUE);
        let terminal = unsafe { slab::raw::Vacant::claim(&self.route.owner.slots) };
        Grant::new(self.route, self.issue, Group::VALUE, terminal)
    }
}
