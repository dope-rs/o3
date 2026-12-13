use crate::{
    buffer::{segments, write::consume},
    depot::{
        arena::linked::{self, fifo::ends},
        capacity,
    },
    mem::{Rejected, slot},
};
use std::{cmp::Ordering, convert::Infallible, mem::ManuallyDrop, num::NonZero, ops::Deref};

pub(super) fn import<'d, H: Deref<Target = segments::raw::Plain<'d>>>(
    target: &mut super::Lane<'d, H, true>,
    source: segments::raw::Held<segments::raw::Run<'d>>,
) -> Result<(), Rejected<segments::raw::Held<segments::raw::Run<'d>>, segments::Error>> {
    let bound = Bound::from(&source);
    let added = bound.totals();
    let right = bound.state;
    let pool = &*target.root;
    let Some(key) = &mut target.live else {
        let nodes = capacity::Count::new(added.nodes.get());
        if let Err(space) = pool.admit(nodes, added.nodes.get() > 1) {
            return Err(Rejected::new(source, space.into()));
        }
        let incoming = unsafe { super::move_owner(pool, source, &right, added.nodes) };
        target.live = Some(unsafe { super::fresh(pool, incoming, added) });
        return Ok(());
    };
    let mut source = ManuallyDrop::new(source);
    let result = match key.decode() {
        Occupied::Single(index) => unsafe {
            extend(
                super::Single::new(index, pool),
                key,
                &mut source,
                &right,
                added,
            )
        },
        Occupied::Multi(index) => unsafe {
            extend(
                super::Multi::new(index, pool),
                key,
                &mut source,
                &right,
                added,
            )
        },
    };
    match result {
        Ok(()) => Ok(()),
        Err(error) => Err(Rejected::new(ManuallyDrop::into_inner(source), error)),
    }
}

unsafe fn extend<'d>(
    place: impl super::Place<segments::raw::Run<'d>, ()>,
    key: &mut segments::raw::Live,
    source: &mut segments::raw::Held<segments::raw::Run<'d>>,
    right: &Occupied,
    added: segments::raw::Totals,
) -> Result<(), segments::Error> {
    let total = place.totals().try_join(added)?;
    let nodes = capacity::Count::new(added.nodes.get());
    let origin = unsafe { slot::raw::Guard::occupied(source) };
    let _ = unsafe {
        super::try_existing::<_, _, _, _, _, 1, false>(place, key, origin, right, [nodes], total)
    }?;
    Ok(())
}

/// A decoded key whose retained owner is known to be nonempty.
#[derive(Clone, Copy)]
pub(in crate::buffer::segments::raw) enum Occupied<S = linked::raw::Index, M = linked::raw::Index> {
    Single(S),
    Multi(M),
}
impl Occupied {
    /// # Safety
    /// key solely owns this unborrowed partition; root remains live through its return.
    /// Afterward the consumed key may only be overwritten or dropped.
    pub(in crate::buffer::segments::raw) unsafe fn clear<T, L>(
        self,
        root: &segments::raw::Header<T, L>,
    ) {
        match self {
            Self::Single(index) => unsafe { super::clear::<false, _, _>(root, index) },
            Self::Multi(index) => unsafe { super::clear::<true, _, _>(root, index) },
        }
    }

    pub(super) fn try_cut<'d>(
        lane: super::Lent<'_, 'd>,
        amount: NonZero<usize>,
    ) -> Result<segments::raw::Data<'d, (), Infallible>, segments::Error> {
        let (key, pool) = (lane.live, lane.pool);
        let live = key
            .as_ref()
            .ok_or(segments::Error::Boundary(consume::Error::empty(amount)))?;
        let bound = Bound {
            root: pool,
            state: live.decode(),
        };
        let whole = bound.len();
        match amount.cmp(&whole) {
            Ordering::Greater => {
                return Err(segments::Error::Boundary(consume::Error::new(
                    amount,
                    whole.get(),
                )));
            }
            Ordering::Equal => {
                let state = match bound.state {
                    Self::Single(index) => {
                        let owner = segments::raw::Claim(&pool.nodes, index).take();
                        *key = None;
                        segments::raw::State::Contiguous { owner, inline: () }
                    }
                    Self::Multi(_) => {
                        let root = pool.try_hold().map_err(segments::Error::Retain)?;
                        let packed = live.0;
                        *key = None;
                        segments::raw::State::Plain(segments::raw::Held {
                            root,
                            key: segments::raw::Live(packed),
                        })
                    }
                };
                return Ok(segments::raw::Data { state });
            }
            Ordering::Less => {}
        }
        let proper = segments::raw::Proper {
            source: bound,
            amount,
        };
        let (selected, []) = unsafe { segments::raw::Selection::new::<0>(proper) };
        let cut = selected
            .boundary
            .map(segments::raw::Boundary::retain)
            .transpose()?;
        let prefix = selected.prefix;
        if prefix.total.nodes.get() == 1 {
            let owner = unsafe { prefix.single(pool, key, cut) };
            return Ok(segments::raw::Data {
                state: segments::raw::State::Contiguous { owner, inline: () },
            });
        }
        let root = pool.try_hold().map_err(segments::Error::Retain)?;
        pool.admit(
            capacity::Count::new(u32::from(cut.is_some())),
            prefix.rest.get() > 1,
        )?;
        let split = match cut {
            Some(split) => {
                let slot = unsafe { linked::raw::Vacant::reserve(&pool.nodes) };
                Some(slot.insert(split.take()))
            }
            None => None,
        };
        let key = unsafe { prefix.partition(pool, key, split) };
        Ok(segments::raw::Data {
            state: segments::raw::State::Plain(segments::raw::Held { root, key }),
        })
    }
}

pub(in crate::buffer::segments::raw) struct Bound<'a, T, L = ()> {
    pub(in crate::buffer::segments::raw) root: &'a segments::raw::Header<T, L>,
    pub(in crate::buffer::segments::raw) state: Occupied,
}

const _: () =
    assert!(size_of::<Bound<'static, segments::raw::Run<'static>>>() == 2 * size_of::<usize>());

impl<'a, T, L> From<&'a segments::raw::Held<T, L>> for Bound<'a, T, L> {
    fn from(held: &'a segments::raw::Held<T, L>) -> Self {
        Self {
            root: &held.root,
            state: held.key.decode(),
        }
    }
}

pub(in crate::buffer::segments::raw) struct Member<'a, T> {
    store: &'a linked::raw::Store<T>,
    index: linked::raw::Index,
}

impl<'a, T> Member<'a, T> {
    pub(in crate::buffer::segments::raw) fn address(&self) -> *const () {
        self.store
            .pointer()
            .as_ptr()
            .wrapping_add(self.index.raw() as usize)
            .cast()
    }

    pub(in crate::buffer::segments::raw) fn get(self) -> &'a T {
        unsafe { self.store.value(self.index) }
    }

    pub(in crate::buffer::segments::raw) fn index(&self) -> linked::raw::Index {
        self.index
    }
}

impl<'a, T, L> Bound<'a, T, L> {
    pub(super) unsafe fn detach(
        self,
        _: &mut segments::raw::Live,
    ) -> ends::Exclusive<linked::raw::Index> {
        match self.state {
            Occupied::Single(index) => unsafe { super::Single::new(index, self.root) }.detach(),
            Occupied::Multi(index) => segments::raw::Claim(&self.root.rows, index).take().links,
        }
    }

    pub(in crate::buffer::segments::raw) fn entry(
        &self,
    ) -> Occupied<Member<'a, T>, Member<'a, segments::raw::Descriptor<L>>> {
        match self.state {
            Occupied::Single(index) => Occupied::Single(Member {
                store: &self.root.nodes,
                index,
            }),
            Occupied::Multi(index) => Occupied::Multi(Member {
                store: &self.root.rows,
                index,
            }),
        }
    }

    pub(in crate::buffer::segments::raw) fn first(&self) -> Member<'a, T> {
        match self.entry() {
            Occupied::Single(node) => node,
            Occupied::Multi(row) => Member {
                store: &self.root.nodes,
                index: row.get().links.head_raw(),
            },
        }
    }

    pub(in crate::buffer::segments::raw) fn head(&self) -> linked::raw::Index {
        self.first().index()
    }

    pub(in crate::buffer::segments::raw) fn total<P: segments::raw::Total>(&self) -> P
    where
        T: segments::raw::Measure,
        segments::raw::Totals<L>: segments::raw::Measure,
    {
        match self.entry() {
            Occupied::Single(node) => P::of(node.get()),
            Occupied::Multi(row) => P::of(&row.get().totals),
        }
    }
}

impl<T, L: Copy> Bound<'_, T, L> {
    pub(in crate::buffer::segments::raw) fn totals(&self) -> segments::raw::Totals<L>
    where
        segments::raw::Totals<L>: for<'x> From<&'x T>,
    {
        match self.entry() {
            Occupied::Single(node) => segments::raw::Totals::from(node.get()),
            Occupied::Multi(row) => row.get().totals,
        }
    }
}

impl Bound<'_, segments::raw::Run<'_>> {
    pub(in crate::buffer::segments::raw) fn len(&self) -> NonZero<usize> {
        match self.entry() {
            Occupied::Single(node) => node.get().len(),
            Occupied::Multi(row) => row.get().totals.len,
        }
    }

    pub(in crate::buffer::segments::raw) fn usage(&self) -> (segments::Count, usize) {
        match self.entry() {
            Occupied::Single(_) => (segments::Count::ONE, 0),
            Occupied::Multi(row) => (segments::Count::new(row.get().totals.nodes.get()), 1),
        }
    }
}
