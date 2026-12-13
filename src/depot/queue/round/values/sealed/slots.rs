use crate::{
    alloc,
    base::num::bounded,
    depot::{
        self,
        queue::{
            At, Attach, links,
            round::{
                self, Join, Value,
                values::{
                    Values,
                    sealed::{Address, detach, saved},
                },
            },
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
        let capacity = if Self::TAIL {
            N
        } else {
            alloc::raw::Shape::len(owner.block.extent())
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

impl<'a, T: Copy, const G: usize, const N: usize> At<'a, Values<T, G, N>, Slot> {
    fn node<const CLEAR: bool>(&self) -> &'a Value<T> {
        let (owner, index) = self.parts();
        let node = links::Index::resolve(unsafe { At::new(owner.block.as_ref(), index) });
        if CLEAR && index.is_linked(node.hook()) {
            detach(self, node.hook(), saved(self).get()).idle();
        }
        node
    }

    pub fn get(&self) -> Option<T> {
        self.node::<false>().get()
    }

    pub fn write(&self, value: T) {
        self.node::<true>().set(Some(value));
    }

    pub fn take(&self) -> Option<T> {
        self.node::<true>().take()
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
pub struct Snapshot<'a, T: Copy, const G: usize, const N: usize> {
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

    pub fn attach(&self) {
        let node = self.slot().node::<false>();
        if node.get().is_some() {
            Entry { place: self, node }.append::<false>();
        }
    }

    pub fn push(&self, value: T) {
        let node = self.slot().node::<false>();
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
