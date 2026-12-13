//! Mutations of a resident FIFO and its active lane under a single retained proof.

use crate::depot::{
    self, capacity,
    queue::{
        At, Attach, Linked, Ring, links,
        round::{Track, Value, phase, phase::Ready, values},
    },
};

trait Member<const FRONT: bool>: depot::Predicate {}

impl Member<false> for Ready<phase::Linked> {}
impl Member<true> for Ready<phase::Head> {}

/// Borrowed projections of one resident lane. Mutation requires a complete source proof.
#[derive(Debug)]
pub struct Join<'a, H: ?Sized, L: ?Sized> {
    pub hooks: &'a H,
    pub lanes: &'a L,
    pub entries: &'a links::raw::Chain,
    pub active: &'a links::raw::Cycle,
    pub index: links::Index,
}

impl<'a, H: depot::raw::Hooks + ?Sized, L: depot::raw::Hooks + ?Sized> Join<'a, H, L> {
    pub fn insert(source: depot::raw::Proof<(Self, links::Index), Ready<phase::Vacant>>) {
        let (lane, index) = source.into_inner();
        let vacant = unsafe { At::new(lane.hooks, index) }.claim();
        Attach(lane, vacant).push();
    }

    pub fn remove(
        source: depot::raw::Proof<(Self, links::Index), Ready<phase::Linked>>,
    ) -> links::raw::Detached<'a> {
        let member = Self::member::<false, _>(source);
        member.detach::<false>()
    }

    pub fn head<const ROTATE: bool>(
        source: depot::raw::Proof<(Self, links::Index), Ready<phase::Head>>,
    ) -> links::raw::Detached<'a> {
        let head = Self::member::<true, _>(source);
        head.detach::<ROTATE>()
    }

    fn member<const FRONT: bool, P: Member<FRONT>>(
        source: depot::raw::Proof<(Self, links::Index), P>,
    ) -> Linked<'a, Self, FRONT, false> {
        let (lane, index) = source.into_inner();
        let hook = unsafe { lane.hooks.hook_raw(index) };
        Linked(lane, index, hook)
    }
}

impl<'a, H: depot::raw::Hooks + ?Sized, L: depot::raw::Hooks + ?Sized> Attach<'a, Join<'a, H, L>> {
    pub(in crate::depot::queue) fn push(self) {
        let Self(lane, vacant) = self;
        if let links::raw::Insertion::First = unsafe { lane.entries.push(lane.hooks, vacant) } {
            let slot = unsafe { At::new(lane.lanes, lane.index) }.claim();
            links::raw::Cycle::insert::<0>(Attach((lane.active, lane.lanes), slot));
        }
    }
}

impl<
    'a,
    H: depot::raw::Hooks + ?Sized,
    L: depot::raw::Hooks + ?Sized,
    const FRONT: bool,
    const ACTIVE: bool,
> Linked<'a, Join<'a, H, L>, FRONT, ACTIVE>
{
    pub(in crate::depot::queue) fn detach<const ROTATE: bool>(self) -> links::raw::Detached<'a> {
        let Self(lane, index, hook) = self;
        let first = FRONT || hook.prev_index().is_none();
        let (vacant, last) = unsafe {
            lane.entries
                .detach_hook::<FRONT, 0, _>(lane.hooks, index, hook)
        };
        if first && last {
            links::raw::Cycle::remove(Ring::<_, ACTIVE>(lane.active, lane.lanes, lane.index));
        } else if ROTATE {
            links::raw::Cycle::requeue(Ring::<_, ACTIVE>(lane.active, lane.lanes, lane.index));
        }
        vacant
    }
}

impl<'a, H: depot::raw::Hooks + ?Sized, L: depot::raw::Hooks + ?Sized>
    Linked<'a, Join<'a, H, L>, true, false>
{
    pub(in crate::depot::queue::round) fn rotate(self) -> links::Index {
        let Self(lane, index, hook) = self;
        let next = unsafe { lane.entries.rotate::<0, _>(lane.hooks, index, hook, true) };
        links::raw::Cycle::requeue(Ring::<_, false>(lane.active, lane.lanes, lane.index));
        next
    }
}

impl<'a, H: ?Sized> Join<'a, H, [Track]> {
    pub(in crate::depot::queue) fn from_lane(
        hooks: &'a H,
        lane: At<'a, [Track], capacity::Physical>,
        active: &'a links::raw::Cycle,
    ) -> Self {
        let (lanes, index) = lane.parts();
        Self {
            hooks,
            lanes,
            entries: links::Index::resolve::<Track>(lane),
            active,
            index,
        }
    }

    pub(in crate::depot::queue) unsafe fn active(
        hooks: &'a H,
        lanes: &'a [Track],
        active: &'a links::raw::Cycle,
    ) -> Option<(Self, links::Index)> {
        let index = active.first()?;
        let lane = Self::from_lane(hooks, unsafe { At::new(lanes, index) }, active);
        let front = unsafe { lane.entries.front_key() };
        Some((lane, front))
    }
}

impl<'a, T: Copy> Join<'a, [Value<T>], [Track]> {
    pub(in crate::depot::queue::round) fn values<const G: usize, const N: usize>(
        lane: At<'a, values::Values<T, G, N>, values::Lane>,
    ) -> Self {
        let (owner, index) = lane.parts();
        Self::from_lane(
            owner.block.as_ref(),
            unsafe { At::new(owner.block.tail(), index) },
            &owner.groups[index.get() % G],
        )
    }
}
