use std::num::NonZero;

use crate::depot::map::{
    Entry,
    keyed::pool::{
        Cut, Handled, Held, Live, Lodged, Lodger, Lodging, Mark, Owner, Park, Pool, Slotted,
    },
};

pub struct Sight<P: Pool> {
    pub(in crate::depot::map::keyed) live: Live<P>,
    pub(in crate::depot::map::keyed) mark: Option<P::Mark>,
}

type Selected<'a, O> = Entry<Held<'a, O>, (Held<'a, O, false>, Mark<O>)>;

impl<P: Pool> Sight<P> {
    pub fn exact<O: Cut<Pool = P>>(owner: &mut O, key: P::Handle) -> Option<Held<'_, O>>
    where
        P: Handled,
    {
        let slot = owner.pool().exact(key)?.slot();
        Some(Held::of(owner, slot))
    }

    pub(super) fn at(pool: &P, slot: NonZero<u32>) -> Option<Self> {
        let mark = match pool.seen(slot) {
            Lodging::Absent => return None,
            Lodging::Listed => None,
            Lodging::Parked(mark) => Some(mark),
        };
        Some(Self {
            live: Live::new(slot),
            mark,
        })
    }

    pub(super) fn view(self, pool: &P) -> Lodged<'_, P> {
        let view = Lodger {
            pool,
            live: self.live,
        };
        match self.mark {
            None => Entry::Occupied(view),
            Some(mark) => Entry::Vacant((view, mark)),
        }
    }
}

impl<P: Park> Sight<P> {
    fn bind<O: Owner<Pool = P>>(self, owner: &mut O) -> Selected<'_, O> {
        let slot = self.live.slot();
        match self.mark {
            None => Entry::Occupied(Held::of(owner, slot)),
            Some(mark) => Entry::Vacant((Held::of(owner, slot), mark)),
        }
    }

    pub fn found<O: Cut<Pool = P>>(owner: &mut O, key: P::Handle) -> Option<Selected<'_, O>>
    where
        P: Handled,
    {
        Some(owner.pool().found(key)?.bind(owner))
    }

    pub fn from_live<X, O: Owner<Pool = P>>(live: Slotted<&mut O, X>) -> Selected<'_, O> {
        let (owner, slot) = live.into_inner();
        let mark = owner.pool().mark(Live::new(slot));
        Self {
            live: Live::new(slot),
            mark,
        }
        .bind(owner)
    }

    pub fn lodged<O: Cut<Pool = P>>(owner: &mut O, slot: NonZero<u32>) -> Option<Selected<'_, O>> {
        Some(Self::at(owner.pool(), slot)?.bind(owner))
    }
}
