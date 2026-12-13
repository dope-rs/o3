use std::cell::Cell;

use crate::{
    alloc,
    base::num::bounded,
    depot::{
        self, capacity, index,
        queue::{
            At, Attach, Linked, links,
            round::{self, Join, Value, values::Values},
        },
    },
};

/// One resident admitted by the owner that controls its initialization.
pub struct Slot;

/// One lane admitted against its original owner's extent.
pub struct Lane;

pub(in crate::depot::queue::round::values) trait Role:
    Sized
{
    const TAIL: bool;

    fn try_at<T: Copy, const G: usize, const N: usize>(
        self,
        owner: &Values<T, G, N>,
        index: usize,
    ) -> Result<At<'_, Values<T, G, N>, Self>, depot::Bounds> {
        let extent = owner.block.extent();
        let capacity = if Self::TAIL {
            alloc::raw::Shape::tail_len(extent)
        } else {
            alloc::raw::Shape::len(extent)
        };
        let key = links::Index::within(index, capacity as u32)
            .ok_or(depot::Bounds { index, capacity })?;
        Ok(unsafe { At::new(owner, key) })
    }
}

impl Role for Slot {
    const TAIL: bool = false;
}

impl Role for Lane {
    const TAIL: bool = true;
}

impl Lane {
    pub(in crate::depot::queue::round::values) fn at<
        T: Copy,
        const G: usize,
        const N: usize,
        const MAX: u32,
    >(
        self,
        owner: &Values<T, G, N>,
        index: bounded::raw::U32<0, MAX>,
    ) -> At<'_, Values<T, G, N>, Self> {
        const { assert!((MAX as usize) < N, "lane") };
        unsafe { At::new(owner, index.into()) }
    }
}

type Address<'a, T, const G: usize, const N: usize> = At<'a, Values<T, G, N>, Slot>;

impl Slot {
    pub(in crate::depot::queue::round::values) fn at<T: Copy, const G: usize, const N: usize>(
        self,
        source: depot::raw::Proof<(&Values<T, G, N>, links::Index), capacity::Physical>,
    ) -> Address<'_, T, G, N> {
        let (owner, index) = source.into_inner();
        unsafe { At::new(owner, index) }
    }
}

fn node<'a, const CLEAR: bool, T: Copy, const G: usize, const N: usize>(
    slot: &Address<'a, T, G, N>,
) -> &'a Value<T> {
    let (owner, index) = slot.parts();
    let node = links::Index::resolve(unsafe { At::new(owner.block.as_ref(), index) });
    if CLEAR && index.is_linked(node.hook()) {
        detach(slot, node.hook(), saved(slot).get()).idle();
    }
    node
}

fn saved<'a, T: Copy, const G: usize, const N: usize>(
    slot: &Address<'a, T, G, N>,
) -> &'a Cell<links::Index> {
    let (owner, index) = slot.parts();
    links::Index::resolve(unsafe { At::new(owner.block.values(), index) })
}

fn detach<'a, T: Copy, const G: usize, const N: usize>(
    slot: &Address<'a, T, G, N>,
    hook: &'a links::Hook,
    lane: links::Index,
) -> links::raw::Detached<'a> {
    let (owner, index) = slot.parts();
    let source = Join::values(unsafe { At::new(owner, lane) });
    Linked::<_, false, false>(source, index, hook).detach::<false>()
}

impl<'a, T: Copy, const G: usize, const N: usize> At<'a, Values<T, G, N>, Slot> {
    pub const fn index(&self) -> links::Index {
        self.parts().1
    }

    pub fn get(&self) -> Option<T> {
        node::<false, _, G, N>(self).get()
    }

    pub fn write(&self, value: T) {
        node::<true, _, G, N>(self).set(Some(value));
    }

    pub fn take(&self) -> Option<T> {
        node::<true, _, G, N>(self).take()
    }

    pub fn try_lane(&self, index: usize) -> Result<Snapshot<'a, T, G, N>, round::Bounds> {
        let lane = self.parts().0.try_lane(index)?;
        Ok(unsafe { Snapshot::new(self, lane) })
    }

    pub fn lane<const MAX: u32>(&self, index: bounded::raw::U32<0, MAX>) -> Snapshot<'a, T, G, N> {
        unsafe { Snapshot::new(self, self.parts().0.lane(index)) }
    }
}

impl<'a, T: Copy, const G: usize, const N: usize> At<'a, Values<T, G, N>, Lane> {
    pub fn front(&self) -> Option<T> {
        Some(round::Head::front(self)?.get())
    }

    pub fn pop_front(&self) -> Option<T> {
        Some(round::Head::front(self)?.pop())
    }
}

/// An admitted resident and lane whose membership may change before use.
pub struct Snapshot<'a, T: Copy, const G: usize, const N: usize = 0> {
    owner: &'a Values<T, G, N>,
    position: round::Position,
}

impl<'a, T: Copy, const G: usize, const N: usize> Snapshot<'a, T, G, N> {
    /// # Safety
    /// The lane was admitted against the lane extent of this slot's exact owner.
    unsafe fn new(slot: &Address<'a, T, G, N>, lane: At<'a, Values<T, G, N>, Lane>) -> Self {
        let (owner, index) = slot.parts();
        let lane = lane.parts().1;
        Self {
            owner,
            position: round::Position { lane, index },
        }
    }

    pub fn slot(&self) -> At<'a, Values<T, G, N>, Slot> {
        unsafe { At::new(self.owner, self.position.index) }
    }

    pub fn insert(source: depot::raw::Proof<&Self, index::Initialized<Values<T, G, N>>>) {
        let place = source.into_inner();
        Entry {
            place,
            node: node::<false, _, G, N>(&place.slot()),
        }
        .append::<false>();
    }

    pub fn attach(&self) {
        let node = node::<false, _, G, N>(&self.slot());
        if node.get().is_some() {
            Entry { place: self, node }.append::<false>();
        }
    }

    pub fn push(&self, value: T) {
        let node = node::<false, _, G, N>(&self.slot());
        node.set(Some(value));
        Entry { place: self, node }.append::<true>();
    }
}

/// An initialized resident retained only until the immediate placement commits.
struct Entry<'p, 'a, T: Copy, const G: usize, const N: usize> {
    place: &'p Snapshot<'a, T, G, N>,
    node: &'a Value<T>,
}

impl<'p, 'a, T: Copy, const G: usize, const N: usize> Entry<'p, 'a, T, G, N> {
    fn append<const REQUEUE: bool>(self) {
        let owner = self.place.owner;
        let round::Position { index, lane } = self.place.position;
        let hook = self.node.hook();
        let slot = self.place.slot();
        let saved = saved(&slot);
        let source = if index.is_linked(hook) {
            Some(saved.get())
        } else {
            None
        };
        if !REQUEUE && source == Some(lane) {
            return;
        }
        let target = Join::values(unsafe { At::new(owner, lane) });
        let vacant = match source {
            Some(source) => detach(&slot, hook, source),
            None => unsafe { At::new(hook, index) }.claim_hook(),
        };
        Attach(target, vacant).push();
        saved.set(lane);
    }
}
