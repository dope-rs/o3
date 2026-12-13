use std::{convert::Infallible, mem::MaybeUninit, num::NonZero};

use crate::{
    alloc,
    depot::{
        self, Membership,
        map::{
            self,
            keyed::{
                Cell, linked,
                pool::{Gone, Held, Live, Lodging, Owner as _, Planned, Pool, Room, Split, Steady},
            },
        },
        queue::{indexed::fifo, links},
    },
};

type State<R, M> = MaybeUninit<(R, MaybeUninit<M>)>;
type Cells = Box<[Option<linked::Link>]>;
type Table<R, const N: usize, M, const P: usize> = linked::Table<Rows<R, N, M, P>, Cells>;
type Place<'a, R, const N: usize, M, const P: usize> =
    map::Entry<Held<'a, Table<R, N, M, P>>, linked::Spare<'a, Rows<R, N, M, P>, Cells>>;
type Selected<'a, R, const N: usize, M, const P: usize> = (
    &'a mut MaybeUninit<M>,
    Membership<'a, (), State<R, M>, N, P>,
);

pub struct Mark<'a, R, const N: usize, M, const P: usize>(
    &'a mut MaybeUninit<M>,
    fifo::Plane<'a, (), State<R, M>, N, P, false>,
);

impl<R, const N: usize, M: Copy, const P: usize> Mark<'_, R, N, M, P> {
    pub fn push_back(self, value: M) {
        self.0.write(value);
        self.1.push_back(());
    }
}

/// A fixed record per active slot, with independent counted FIFO memberships.
pub struct Rows<R, const N: usize, M: Copy = (), const P: usize = 0> {
    nodes: fifo::raw::Store<(), State<R, M>, N>,
}

/// Exclusive access to the secondary memberships of a borrowed record.
pub struct Side<'a, R, const N: usize, M = (), const P: usize = 0>(
    fifo::raw::Entry<'a, (), State<R, M>, N>,
);

impl<R, const N: usize, M: Copy, const P: usize> Rows<R, N, M, P> {
    pub fn first<const Q: usize>(&self) -> Option<&R> {
        let head = self.nodes.queue::<Q>().head()?;
        // SAFETY: each membership requires a live primary record until the last unlink.
        Some(unsafe { &head.state().assume_init_ref().0 })
    }

    pub fn marked(&self) -> Option<M> {
        const { assert!(P > 0 && P < N) };
        let head = self.nodes.queue::<P>().head()?;
        Some(unsafe { head.state().assume_init_ref().1.assume_init() })
    }

    pub fn len_in<const Q: usize>(&self) -> usize {
        self.nodes.queue::<Q>().len()
    }

    pub fn is_empty<const Q: usize>(&self) -> bool {
        self.nodes.queue::<Q>().is_empty()
    }

    fn listed_at(&self, index: links::Index) -> Option<bool> {
        Some(self.nodes.get(index.get())?.is_linked::<0>())
    }
}

impl<R: Cell, const N: usize, M: Copy, const P: usize> Rows<R, N, M, P> {
    fn selected<'a>(slot: &'a mut Held<'_, Table<R, N, M, P>>) -> Selected<'a, R, N, M, P> {
        const { assert!(P > 0 && P < N) };
        let index = links::Index::from(slot.slot());
        let nodes = &mut slot.owner.pool.nodes;
        let resident = nodes.resident_ptr(index);
        unsafe {
            let plane = fifo::raw::Entry::at(nodes, index).classify::<P>();
            (&mut (*resident).assume_init_mut().1, plane)
        }
    }

    pub fn vacancy<'a>(slot: &'a mut Held<'_, Table<R, N, M, P>>) -> Option<Mark<'a, R, N, M, P>> {
        let (value, map::Entry::Vacant(plane)) = Self::selected(slot) else {
            return None;
        };
        Some(Mark(value, plane))
    }

    pub fn unmark<'a>(slot: &'a mut Held<'_, Table<R, N, M, P>>) -> Mark<'a, R, N, M, P> {
        let (value, plane) = Self::selected(slot);
        Mark(value, plane.unlink())
    }

    pub fn through(table: &mut Table<R, N, M, P>, bound: M) -> Option<Held<'_, Table<R, N, M, P>>>
    where
        M: Ord,
    {
        const { assert!(P > 0 && P < N) };
        let (index, state, plane) = fifo::Lane::<_, _, N, _, P>::selected(&mut table.pool.nodes)?;
        if unsafe { state.assume_init_ref().1.assume_init() } > bound {
            return None;
        }
        plane.clear();
        Some(Held::of(table, index.position()))
    }

    pub fn front<const Q: usize, const POP: bool>(
        table: &mut Table<R, N, M, P>,
    ) -> Option<Held<'_, Table<R, N, M, P>>> {
        const { assert!(Q < N && (!POP || Q != 0)) };
        let lane = table.pool().nodes.queue::<Q>();
        let head = if POP { lane.next()?.0 } else { lane.head()? };
        let slot = head.position().position();
        Some(Held::of(table, slot))
    }

    pub fn at(table: &mut Table<R, N, M, P>, index: links::Index) -> Option<Place<'_, R, N, M, P>> {
        let slot = index.position();
        Some(if table.pool().listed_at(index)? {
            map::Entry::Occupied(Held::of(table, slot))
        } else {
            // SAFETY: this slot belongs to the exclusively borrowed table and has no record.
            let room = unsafe { depot::raw::Proof::vacant(table, slot) };
            map::Entry::Vacant(linked::Spare::from_room(room))
        })
    }
}

impl<R, const N: usize, M: Copy, const P: usize> Planned for Rows<R, N, M, P> {
    fn try_new(plan: map::Plan) -> Result<Self, alloc::Error> {
        Ok(Self {
            nodes: fifo::raw::Store::try_count(plan.capacity())?,
        })
    }
}

impl<R, const N: usize, M: Copy, const P: usize> Steady for Rows<R, N, M, P> {}

impl<R, const N: usize, M: Copy, const P: usize> Pool for Rows<R, N, M, P> {
    type Record = R;
    type Mark = Infallible;

    fn limit(&self) -> usize {
        self.nodes.capacity()
    }

    fn seen(&self, slot: NonZero<u32>) -> Lodging {
        if self.listed_at(slot.into()) == Some(true) {
            Lodging::Listed
        } else {
            Lodging::Absent
        }
    }

    fn fill(room: Room<'_, Self>, record: R) {
        let (owner, slot) = room.into_parts();
        let index = links::Index::from(slot);
        // SAFETY: Room names one vacant position in this store. Publish only after writing.
        unsafe {
            owner
                .nodes
                .resident_ptr(index)
                .write(MaybeUninit::new((record, MaybeUninit::uninit())));
            fifo::raw::Entry::at(&owner.nodes, index).write_back::<0, false>(());
        }
    }

    fn live(&self, slot: Live<Self>) -> &R {
        // SAFETY: the directory keeps this record active through the shared borrow.
        unsafe {
            &fifo::raw::Entry::at(&self.nodes, slot.slot().into())
                .state()
                .assume_init_ref()
                .0
        }
    }

    fn live_mut(&mut self, slot: Live<Self>) -> &mut R {
        // SAFETY: the unique pool loan excludes withdrawal or reuse of this live slot.
        unsafe {
            &mut (*self.nodes.resident_ptr(slot.slot().into()))
                .assume_init_mut()
                .0
        }
    }

    fn take(&mut self, slot: Live<Self>) -> Gone<Self> {
        let index = links::Index::from(slot.slot());
        // SAFETY: consume every hook of this live slot before moving out the sole record.
        let record = unsafe {
            fifo::raw::Entry::at(&self.nodes, index).release();
            self.nodes.resident_ptr(index).read().assume_init().0
        };
        Gone {
            record,
            moved: None,
        }
    }
}

impl<R, const N: usize, M: Copy, const P: usize> Split for Rows<R, N, M, P> {
    type Side<'a>
        = Side<'a, R, N, M, P>
    where
        Self: 'a;

    fn split(&mut self, slot: Live<Self>) -> (&mut R, Side<'_, R, N, M, P>) {
        let index = links::Index::from(slot.slot());
        let record = self.nodes.resident_ptr(index);
        // SAFETY: the live record and secondary hooks are disjoint. Side exposes no state.
        unsafe {
            let side = Side(fifo::raw::Entry::at(&self.nodes, index));
            (&mut (*record).assume_init_mut().0, side)
        }
    }
}

impl<'a, R, const N: usize, M, const P: usize> Side<'a, R, N, M, P> {
    pub fn plane<const Q: usize>(self) -> Membership<'a, (), State<R, M>, N, Q> {
        const { assert!(0 < Q && Q < N && Q != P) };
        // SAFETY: this consumes the exclusive side loan and cannot unlink plane zero.
        unsafe { self.0.classify::<Q>() }
    }
}

impl<R, const N: usize, M: Copy, const P: usize> Drop for Rows<R, N, M, P> {
    fn drop(&mut self) {
        // SAFETY: plane zero lists exactly the remaining initialized records.
        unsafe { self.nodes.drop_states() };
    }
}
