//! Fixed-capacity, ownership-preserving protocol group queues.

use std::{mem, ops};

pub use sealed::{
    entry::{Batch, Entry},
    fill::{Cursor, Fill, Full, Lent, Open, Run, Seat},
};

use crate::{
    alloc,
    depot::{
        self,
        arena::slab::key,
        array::Index,
        capacity::Count,
        index::Initialized,
        queue::{
            indexed::{slab, slab::phase},
            links, tagged,
        },
    },
    mem::{Lease, Return, credit, lease},
};

pub mod capacity;
pub mod drain;
mod sealed;

use sealed::trees;

#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryTag {}

type Row<S> = depot::raw::Proof<(S, links::Index), Initialized<tagged::raw::Hook>>;

/// Exact capacity rejection without a partially completed operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<const LANES: usize> {
    Entries(credit::Error),
    Owners {
        lane: Index<LANES>,
        capacity: capacity::Count<LANES>,
        key: u64,
    },
    Branches {
        lane: Index<LANES>,
        capacity: capacity::Count<LANES>,
        key: u64,
    },
}

impl<const LANES: usize> Error<LANES> {
    fn owner<V>(
        lane: Index<LANES>,
        key: u64,
        cause: trees::Error,
        entries: &Entries<V, LANES>,
    ) -> Self {
        let capacity = capacity::Count::of(entries);
        match cause {
            trees::Error::Owners => Self::Owners {
                lane,
                capacity,
                key,
            },
            trees::Error::Branches => Self::Branches {
                lane,
                capacity,
                key,
            },
        }
    }
}

/// A selected record still linked in its ledger.
#[must_use]
pub struct Front<'a, V, const LANES: usize> {
    ledger: &'a mut Ledger<V, LANES>,
    entry: trees::Node<EntryTag>,
    lane: Index<LANES>,
}

impl<'a, V, const LANES: usize> Front<'a, V, LANES> {
    pub fn get(&self) -> &V {
        &sealed::front(self).0
    }

    pub fn unlink(self) -> Detached<'a, V, LANES> {
        Detached(Lease::open(sealed::unlink(self), ()))
    }

    pub fn remove(self) -> V {
        self.unlink().remove()
    }

    pub fn take(mut self) -> (V, Vacancy<'a, V, LANES>) {
        let lane = self.lane;
        let ((value, links), slot) = sealed::linked(&mut self).take(lane);
        let (_, index) = slot.into_owner();
        let ledger = self.ledger;
        ledger.map.detach::<false>(&links.owner, lane, links.next);
        (
            value,
            Vacancy {
                ledger,
                index,
                owner: links.owner,
                lane,
            },
        )
    }
}

/// Owns the unlinked payload and its physical slot until disposal.
#[must_use]
pub struct Detached<'a, V, const LANES: usize>(Lease<Record<'a, V, LANES>, lease::Open>);

impl<V, const LANES: usize> ops::Deref for Detached<'_, V, LANES> {
    type Target = V;

    fn deref(&self) -> &V {
        &self.0.sink().as_ref().0
    }
}

impl<V, const LANES: usize> Detached<'_, V, LANES> {
    pub fn get_mut(&mut self) -> &mut V {
        &mut self.0.parts_mut().0.as_mut().0
    }

    pub fn remove(self) -> V {
        let ((value, _), _) = self.0.into_parts().0.into_spare();
        value
    }

    /// Releases the slot without running the payload's destructor.
    pub fn forget(self) {
        self.0.into_parts().0.forget();
    }
}

impl<V, const LANES: usize> Return for Record<'_, V, LANES> {
    type Item = ();

    fn return_item(self, (): ()) {
        self.discard();
    }
}

struct Links {
    owner: trees::Node<trees::Tag>,
    next: Option<trees::Node<EntryTag>>,
}

type Stored<V> = (V, Links);

/// An extracted value's slot and detached owner affiliation, retained together.
#[must_use]
pub struct Vacancy<'a, V, const LANES: usize> {
    ledger: &'a mut Ledger<V, LANES>,
    index: links::Index,
    owner: trees::Node<trees::Tag>,
    lane: Index<LANES>,
}

impl<V, const LANES: usize> Drop for Vacancy<'_, V, LANES> {
    fn drop(&mut self) {
        drop(Vacant {
            core: &mut self.ledger.entries,
            index: self.index,
            phase: phase::Restore(self.lane),
        });
        self.ledger.map.prune(&self.owner, None);
    }
}

impl<V, const LANES: usize> Vacancy<'_, V, LANES> {
    pub fn restore(self, value: V) {
        let slot = Vacant {
            core: &mut self.ledger.entries,
            index: self.index,
            phase: phase::Restore(self.lane),
        };
        let owner = trees::Node::new(self.owner.index());
        let entry = self.ledger.map.get_mut(&owner);
        let next = self
            .lane
            .get_mut(&mut entry.heads)
            .replace(trees::Node::new(slot.index));
        if next.is_none() {
            *self.lane.get_mut(&mut entry.tails) = Some(trees::Node::new(slot.index));
        }
        *self.lane.get_mut(&mut self.ledger.map.lengths) += 1;
        slot.restore((value, Links { owner, next }));
        mem::forget(self);
    }
}

impl<V, const LANES: usize> Ledger<V, LANES> {
    pub fn available(&self) -> usize {
        self.entries.available()
    }
    pub fn is_full(&self) -> bool {
        self.entries.is_full()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn lane_len(&self, lane: Index<LANES>) -> usize {
        *lane.get(&self.map.lengths) as usize
    }

    pub fn front(&self, lane: Index<LANES>) -> Option<&V> {
        Some(&self.entries.front_pair(lane)?.1.0)
    }

    pub fn owner(&self, key: u64) -> Option<Owner<'_, V, LANES>> {
        Some(Owner {
            entries: &self.entries,
            heads: &self.map.find(key)?.0.heads,
        })
    }
}

pub struct Owner<'a, V, const LANES: usize> {
    entries: &'a Entries<V, LANES>,
    heads: &'a [Option<trees::Node<EntryTag>>; LANES],
}

impl<'a, V, const LANES: usize> Owner<'a, V, LANES> {
    pub fn iter(&self, lane: Index<LANES>) -> Iter<'a, V, LANES> {
        Iter {
            entries: self.entries,
            next: lane.get(self.heads).as_ref(),
        }
    }
}

/// Borrows one owner's unchanged lane in publication order.
pub struct Iter<'a, V, const LANES: usize> {
    entries: &'a Entries<V, LANES>,
    next: Option<&'a trees::Node<EntryTag>>,
}

impl<'a, V, const LANES: usize> Iterator for Iter<'a, V, LANES> {
    type Item = &'a V;

    fn next(&mut self) -> Option<Self::Item> {
        let (value, links) = sealed::row(self)?;
        self.next = links.next.as_ref();
        Some(value)
    }
}

/// Bounded wire lanes and per-owner chains over one canonical value store.
pub struct Ledger<V, const LANES: usize> {
    entries: Entries<V, LANES>,
    map: trees::Tree<LANES>,
}

impl<V, const LANES: usize> Ledger<V, LANES> {
    pub const fn record_bytes() -> usize {
        mem::size_of::<Stored<V>>()
            + mem::size_of::<key::Handle<EntryTag, { u32::MAX }, links::Index>>()
            + mem::size_of::<links::Hook>()
            + trees::Tree::<LANES>::record_bytes()
    }

    pub fn try_new(capacity: capacity::Count<LANES>) -> Result<Self, alloc::Error> {
        Ok(Self {
            entries: slab::Slab::try_group(capacity)?,
            map: trees::Tree::try_new(capacity)?,
        })
    }

    pub fn bind_front(&mut self, lane: Index<LANES>) -> Option<Front<'_, V, LANES>> {
        self.select([(lane, ())]).map(|((), front)| front)
    }

    pub fn select<I, const N: usize>(
        &mut self,
        order: [(Index<LANES>, I); N],
    ) -> Option<(I, Front<'_, V, LANES>)> {
        let (lane, item, entry) = slab::Slot::select(&mut self.entries, order)?;
        let index = entry.index();
        Some((
            item,
            Front {
                ledger: self,
                entry: trees::Node::new(index),
                lane,
            },
        ))
    }
}

const _: () = {
    assert!(mem::size_of::<Stored<u64>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Front<'static, u64, 2>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Detached<'static, u64, 2>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Vacancy<'static, u64, 2>>() == 3 * mem::size_of::<usize>());
    assert!(mem::size_of::<Index<2>>() == 1);
    assert!(mem::size_of::<Option<Index<2>>>() == 1);
};

/// One reserved slot retaining its admission or restoration phase.
type Vacant<'a, V, const N: usize, P> =
    slab::Vacant<'a, Stored<V>, EntryTag, { u32::MAX }, tagged::raw::Hook, N, Count, P>;

type Record<'a, V, const N: usize> =
    slab::Slot<'a, Stored<V>, EntryTag, { u32::MAX }, tagged::raw::Hook, N, Count, false>;

type Entries<V, const N: usize> =
    slab::Slab<Stored<V>, EntryTag, { u32::MAX }, tagged::raw::Hook, N>;
type Rows<'a, V> = slab::Drain<'a, Stored<V>, EntryTag, { u32::MAX }, 1, Count>;
type Place = (links::Index, Option<links::Index>);
