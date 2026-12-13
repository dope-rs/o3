use std::{convert::Infallible, num::NonZero, pin::Pin};

use crate::{
    alloc,
    base::num::Step,
    depot::{
        self,
        arena::slab::{
            self,
            entries::Exclusive,
            external::{self, errors},
            lookup,
        },
        capacity,
        queue::{links::Index, round::Position},
    },
};

use entries::{Grant, Member};
use owners::Owners;

pub(in crate::depot::queue::round) mod entries;
pub(in crate::depot::queue::round) mod owners;

type Core<T, G> = slab::raw::Core<external::Stamped<T, G>, 1, Exclusive<true>, 1, slab::Lazy>;
type Lookup = lookup::Error<Infallible, Infallible>;
type Parts<'a, T, G, C, E> = (Pin<&'a mut external::Pinned<T, G>>, &'a Owners<C, E>);

#[derive(Debug)]
pub enum Allocation {
    Slots(alloc::Error),
    Owners(alloc::Error),
}

pub struct Anchored<T, G: Step, C, E = ()> {
    slots: external::Pinned<T, G>,
    owners: Owners<C, E>,
}

pub struct Peek<'a, T, G: Step, C, E = ()> {
    slots: &'a Core<T, G>,
    owners: &'a Owners<C, E>,
    exact: Option<Index>,
}

pub struct Turn<'a, T, G: Step, C, E = ()> {
    slots: Pin<&'a mut external::Pinned<T, G>>,
    owners: &'a Owners<C, E>,
    exact: Option<Index>,
}

pub struct Pick<'a, T, G: Step, C, E = ()> {
    turn: Turn<'a, T, G, C, E>,
    head: Option<Position>,
}

impl<T, G: Step, C: Default, E: Default> Anchored<T, G, C, E> {
    pub fn try_new(count: capacity::Count, lanes: NonZero<u32>) -> Result<Self, Allocation> {
        Ok(Self {
            slots: external::Pinned::try_new(count).map_err(Allocation::Slots)?,
            owners: Owners::try_new(count, lanes).map_err(Allocation::Owners)?,
        })
    }
}

impl<T, G: Step, C, E> Anchored<T, G, C, E> {
    pub fn owners(&self) -> &Owners<C, E> {
        &self.owners
    }

    fn split(self: Pin<&mut Self>) -> Parts<'_, T, G, C, E> {
        let this = unsafe { self.get_unchecked_mut() };
        (unsafe { Pin::new_unchecked(&mut this.slots) }, &this.owners)
    }

    pub fn try_grant(self: Pin<&mut Self>) -> Result<Grant<'_, T, G, C, E>, slab::Vacancy> {
        let (slots, owners) = self.split();
        Ok(Grant {
            slot: slots.try_grant()?,
            owners,
        })
    }

    pub fn try_occupied(
        self: Pin<&mut Self>,
        key: external::Key<G>,
    ) -> Result<Member<'_, T, G, C, false, E>, errors::Lookup<G>> {
        let (slots, owners) = self.split();
        let slot = slots.try_occupied(key)?;
        let lane = owners.member(slot.index());
        Ok(Member { slot, lane })
    }

    pub fn peek(&self, exact: Option<Index>) -> Option<Peek<'_, T, G, C, E>> {
        Peek::new(&self.owners, &self.slots.core, exact)
    }

    pub fn select(self: Pin<&mut Self>, exact: Option<Index>) -> Option<Turn<'_, T, G, C, E>> {
        let (slots, owners) = self.split();
        Some(Turn {
            slots,
            owners: owners.admit(exact)?,
            exact,
        })
    }
}

impl<'a, T, G: Step, C, E> Peek<'a, T, G, C, E> {
    fn new(owners: &'a Owners<C, E>, slots: &'a Core<T, G>, exact: Option<Index>) -> Option<Self> {
        Some(Self {
            slots,
            owners: owners.admit(exact)?,
            exact,
        })
    }

    pub fn state(&self) -> Option<&'a C> {
        self.owners.state(self.exact)
    }

    pub fn owners(&self) -> &'a Owners<C, E> {
        self.owners
    }

    pub fn front(&self) -> Option<&'a T> {
        let head = self.owners.head(self.exact)?;
        Some(read(self.slots, head.index))
    }

    pub fn try_at(&self, index: Index) -> Result<&'a T, Lookup> {
        try_at(self.slots, index)
    }
}

impl<'a, T, G: Step, C, E> Turn<'a, T, G, C, E> {
    pub fn state(&self) -> Option<&'a C> {
        self.owners.state(self.exact)
    }

    pub fn front(self) -> Pick<'a, T, G, C, E> {
        let head = self.owners.head(self.exact);
        Pick { turn: self, head }
    }
}

fn read<T, G: Step>(slots: &Core<T, G>, index: Index) -> &T {
    &unsafe { slots.read(index) }.value
}

fn try_at<T, G: Step>(slots: &Core<T, G>, index: Index) -> Result<&T, Lookup> {
    Ok(&slab::raw::Position::try_at(slots, index.raw())?
        .read()
        .value)
}

impl<'a, T, G: Step, C, E> Pick<'a, T, G, C, E> {
    pub fn owners(&self) -> &'a Owners<C, E> {
        self.turn.owners
    }

    pub fn is_empty(&self) -> bool {
        self.head.is_none()
    }

    pub fn get(&self) -> Option<&T> {
        Some(read(&self.turn.slots.core, self.head?.index))
    }

    pub fn try_at(&self, index: Index) -> Result<&T, Lookup> {
        try_at(&self.turn.slots.core, index)
    }

    pub fn try_append(&mut self, index: Index) -> Result<Option<&T>, Lookup> {
        if self.head.is_some_and(|head| head.index == index) {
            return Ok(None);
        }
        let value = try_at(&self.turn.slots.core, index)?;
        let lane = self.turn.owners.append(index);
        if self.head.is_none() && self.turn.exact.is_none_or(|exact| exact == lane) {
            self.head = Some(Position { lane, index });
            Ok(None)
        } else {
            Ok(Some(value))
        }
    }

    pub fn into_member(self) -> Result<Member<'a, T, G, C, true, E>, Self> {
        let Some(head) = self.head else {
            return Err(self);
        };
        let Turn { slots, owners, .. } = self.turn;
        let lane = owners.at(head.lane);
        lane.unlink::<true>(head.index);
        let slot = depot::raw::Project::project(unsafe {
            depot::raw::Proof::initialized((slots, head.index.raw()))
        });
        Ok(Member { slot, lane })
    }
}
