use crate::{
    depot::queue::{
        At, Linked, links,
        round::{self, Join, Track, Value, values},
    },
    mem::sealed,
};

/// The initialized front retained by one lane or active group.
pub struct Head<'a, T: Copy, const G: usize, const N: usize = 0, const ACTIVE: bool = false> {
    owner: &'a values::Values<T, G, N>,
    position: round::Position,
}

impl<T: Copy, const G: usize, const N: usize, const ACTIVE: bool> Head<'_, T, G, N, ACTIVE> {
    fn lane(&self) -> Join<'_, [Value<T>], [Track]> {
        Join::values(unsafe { At::new(self.owner, self.position.lane) })
    }

    fn node(&self) -> &Value<T> {
        links::Index::resolve(unsafe { At::new(self.owner.block.as_ref(), self.position.index) })
    }

    pub fn get(&self) -> T {
        // SAFETY: the live front retains the initialized payload until consumption.
        unsafe { *sealed::initialized(&self.node().get()) }
    }

    pub fn pop(self) -> T {
        let node = self.node();
        let lane = self.lane();
        Linked::<_, true, ACTIVE>(lane, self.position.index, node.hook())
            .detach::<ACTIVE>()
            .idle();
        // SAFETY: detachment changed only links and `Head` owns the initialized value.
        unsafe { *sealed::initialized(&node.take()) }
    }
}

impl<'a, T: Copy, const G: usize, const N: usize> Head<'a, T, G, N> {
    pub(in crate::depot::queue::round) fn front(
        source: &At<'a, values::Values<T, G, N>, values::Lane>,
    ) -> Option<Self> {
        let (owner, lane) = source.parts();
        let index = links::Index::resolve(unsafe { At::new(owner.block.tail(), lane) }).first()?;
        Some(Self {
            owner,
            position: round::Position { lane, index },
        })
    }

    pub fn rotate(&mut self) {
        self.position.index =
            Linked::<_, true, false>(self.lane(), self.position.index, self.node().hook()).rotate();
    }
}

impl<'a, T: Copy, const G: usize, const N: usize> Head<'a, T, G, N, true> {
    pub(in crate::depot::queue::round) fn active<const GROUP: usize>(
        owner: &'a mut values::Values<T, G, N>,
    ) -> Option<Self> {
        let (joined, index) = unsafe {
            Join::active(
                owner.block.as_ref(),
                owner.block.tail(),
                &owner.groups[GROUP],
            )
        }?;
        let lane = joined.index;
        Some(Self {
            owner,
            position: round::Position { lane, index },
        })
    }
}
