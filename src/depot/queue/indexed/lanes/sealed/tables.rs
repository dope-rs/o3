use std::{cell::Cell, ptr};

use crate::{
    alloc,
    depot::{
        self,
        array::Index,
        capacity::Count,
        index::{self, set},
        map::{
            self,
            keyed::exact::{self, phase},
        },
        queue::{
            indexed::{Live, lanes::entry},
            links, pool,
        },
    },
};

type Occupied<'a, K, V, const N: usize> = entry::raw::Slot<'a, K, V, N, phase::Occupied>;
type Vacant<'a, K, V, const N: usize> = entry::raw::Slot<'a, K, V, N, phase::Vacant>;
type Found<'a, K, V, const N: usize> = map::Entry<Occupied<'a, K, V, N>, Vacant<'a, K, V, N>>;

type Rows<K, V, const N: usize> = exact::Table<K, Node<V, N>, Heads<N>>;

pub struct Heads<const N: usize>(
    pub(in crate::depot::queue::indexed::lanes) [links::raw::Chain; N],
);

/// Key-indexed values and their exclusive FIFO membership.
pub struct Table<K: exact::Index, V, const N: usize, S = ()> {
    pub(in crate::depot::queue::indexed::lanes) values: Rows<K, V, N>,
    side: S,
}

pub struct Node<V, const N: usize> {
    pub(in crate::depot::queue::indexed::lanes) lane: Cell<Option<Index<N>>>,
    pub(in crate::depot::queue::indexed::lanes) hook: links::Hook,
    pub(in crate::depot::queue::indexed::lanes) value: V,
}

impl<const N: usize> alloc::Blank for Heads<N> {
    const BLANK: Self = Self([const { links::raw::Chain::new() }; N]);
}

unsafe impl<K: exact::Index, V, const N: usize> depot::raw::Hooks
    for [exact::Row<K, Node<V, N>>]
{
    unsafe fn hook_raw(&self, index: links::Index) -> &links::Hook {
        let peer = exact::Row::peer(unsafe { depot::raw::Proof::initialized((self, index.get())) });
        unsafe { &*ptr::addr_of!((*peer.as_ptr()).hook) }
    }
}

unsafe fn node<K: exact::Index, V, const N: usize>(
    values: &[exact::Row<K, Node<V, N>>],
    index: links::Index,
) -> &Node<V, N> {
    unsafe { &*exact::Row::peer(depot::raw::Proof::initialized((values, index.get()))).as_ptr() }
}

pub(in crate::depot::queue::indexed::lanes) fn shift<K: exact::Index, V, const N: usize>(
    values: &[exact::Row<K, Node<V, N>>],
    heads: &[links::raw::Chain; N],
    source: Index<N>,
    target: Index<N>,
) -> usize {
    if source == target {
        return 0;
    }
    let source = source.get(heads);
    let Some(head) = source.first() else { return 0 };
    let first = unsafe { node(values, head) };
    let mut next = first;
    let mut moved = 0;
    loop {
        next.lane.set(Some(target));
        moved += 1;
        let Some(index) = next.hook.next_index() else {
            break;
        };
        next = unsafe { node(values, index) };
    }
    let target = target.get(heads);
    let join = target
        .last()
        .map(|last| (&first.hook, last, &unsafe { node(values, last) }.hook));
    unsafe { target.splice(source, head, join) };
    moved
}

impl<K: exact::Index, V, const N: usize> Table<K, V, N> {
    pub fn try_new(plan: map::Plan) -> Result<Self, alloc::Error> {
        let () = Index::<N>::VALID;
        Ok(Self {
            values: exact::Table::try_new(plan)?,
            side: (),
        })
    }

    pub fn try_lanes<T>(
        self,
        slots: Count,
    ) -> Result<Table<K, V, N, pool::Lanes<T>>, alloc::Error> {
        let extent = Count::new(self.limit() as u32);
        Ok(Table {
            values: self.values,
            side: pool::Lanes::try_new(pool::Plan::from_counts(slots, extent))?,
        })
    }
}

impl<K: exact::Index, V, const N: usize, S> AsRef<S> for Table<K, V, N, S> {
    fn as_ref(&self) -> &S {
        &self.side
    }
}

impl<K: exact::Index, V, const N: usize, S> Table<K, V, N, S> {
    pub fn limit(&self) -> usize {
        self.values.limit()
    }

    pub const fn len(&self) -> usize {
        self.values.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn get(&self, key: K) -> Option<&V> {
        self.values.get(key).map(|node| &node.value)
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.values.values().map(|node| &node.value)
    }

    pub fn scan(&mut self, indices: impl Iterator<Item = usize>) -> Option<Occupied<'_, K, V, N>> {
        Some(Position::scan(self, indices)?.0)
    }

    pub fn entry(&mut self, key: K) -> Result<Found<'_, K, V, N>, exact::Refusal<K>> {
        Ok(Position::entry(self, key)?.0)
    }

    pub fn occupied(&mut self, key: K) -> Option<Occupied<'_, K, V, N>> {
        Some(Position::occupied(self, key)?.0)
    }

    pub fn try_vacant(&mut self, key: K) -> Result<Vacant<'_, K, V, N>, exact::Refusal<K>> {
        match self.entry(key)? {
            map::Entry::Vacant(slot) => Ok(slot),
            map::Entry::Occupied(slot) => Err(exact::Refusal::Held {
                key,
                stored: slot.key(),
            }),
        }
    }

    pub fn front(&mut self, lane: Index<N>) -> Option<Occupied<'_, K, V, N>> {
        Some(Position::front(self, lane)?.0)
    }

    pub fn back(&self, lane: Index<N>) -> Option<K> {
        let index = lane.get(&self.values.head().0).last()?;
        let peer = exact::Row::peer(unsafe {
            depot::raw::Proof::initialized((self.values.rows(), index.get()))
        });
        Some(peer.key())
    }

    pub fn is_vacant(&self, lane: Index<N>) -> bool {
        lane.get(&self.values.head().0).is_empty()
    }

    pub fn move_all(&mut self, source: Index<N>, target: Index<N>) -> usize {
        shift(self.values.rows(), &self.values.head().0, source, target)
    }

    pub fn clear(&mut self) {
        if self.is_empty() {
            return;
        }
        *self.values.head_mut() = alloc::Blank::BLANK;
        self.values.clear();
    }
}

pub struct Position<'a, S> {
    side: &'a mut S,
    index: usize,
}

impl<'a, T> Position<'a, pool::Lanes<T>> {
    pub fn lane(self) -> pool::Lane<'a, T> {
        depot::raw::Project::project(unsafe {
            depot::raw::Proof::initialized((self.side, self.index))
        })
    }
}

impl<'a, T, U, Tag, const N: usize> Position<'_, pool::Paired<'a, T, U, Tag, N>> {
    pub fn ready(&self) -> set::Entry<&'a set::State<Tag, usize, N>, Tag, usize, N> {
        let ordinal = index::Ordinal::new(self.index);
        depot::raw::Project::project(unsafe {
            depot::raw::Proof::initialized((self.side.state, ordinal))
        })
    }

    pub fn first(&mut self) -> pool::Lane<'_, T> {
        Position::new(&mut self.side.first, self.index).lane()
    }

    pub fn both(&mut self) -> (pool::Lane<'_, T>, pool::Lane<'_, U>) {
        (
            Position::new(&mut self.side.first, self.index).lane(),
            Position::new(&mut self.side.second, self.index).lane(),
        )
    }
}

pub struct Issuer<'a, Tag, const M: usize> {
    plan: map::Plan,
    state: &'a set::State<Tag, usize, M>,
}

type Cold<'a, K, V, const N: usize, Tag, const M: usize> =
    Table<K, V, N, &'a set::State<Tag, usize, M>>;
type Open<'a, K, V, const N: usize, T, U, Tag, const M: usize> =
    Table<K, V, N, pool::Paired<'a, T, U, Tag, M>>;
type Join<'a, K, V, const N: usize, T, U, Tag, const M: usize> =
    Result<Open<'a, K, V, N, T, U, Tag, M>, (Cold<'a, K, V, N, Tag, M>, alloc::Error)>;

impl<'a, Tag, const M: usize> Issuer<'a, Tag, M> {
    pub fn try_new(
        plan: map::Plan,
        state: &'a set::State<Tag, usize, M>,
    ) -> Result<Self, depot::Bounds<Count>> {
        let index = plan.capacity();
        let capacity = state.capacity();
        if index.get() != capacity {
            return Err(depot::Bounds { index, capacity });
        }
        Ok(Self { plan, state })
    }

    pub const fn capacity(&self) -> Count {
        self.plan.capacity()
    }

    pub fn try_table<K: exact::Index, V, const N: usize>(
        self,
    ) -> Result<Cold<'a, K, V, N, Tag, M>, alloc::Error> {
        Ok(Table {
            values: Table::<K, V, N>::try_new(self.plan)?.values,
            side: self.state,
        })
    }

    pub fn try_pair<T, U, K: exact::Index, V, const N: usize>(
        table: Cold<'a, K, V, N, Tag, M>,
        first: Count,
        second: Count,
    ) -> Join<'a, K, V, N, T, U, Tag, M> {
        let side = match pool::Paired::try_new(table.side, first, second) {
            Ok(side) => side,
            Err(error) => return Err((table, error)),
        };
        Ok(Table {
            values: table.values,
            side,
        })
    }
}

impl<'a, K: exact::Index, V, const N: usize, T, U, Tag, const M: usize>
    From<Open<'a, K, V, N, T, U, Tag, M>> for Cold<'a, K, V, N, Tag, M>
{
    fn from(table: Open<'a, K, V, N, T, U, Tag, M>) -> Self {
        Self {
            values: table.values,
            side: table.side.state,
        }
    }
}

impl<'a, S> Position<'a, S> {
    fn new(side: &'a mut S, index: usize) -> Self {
        Self { side, index }
    }

    fn selected<K: exact::Index, V, const N: usize, P: entry::raw::Phase>(
        seat: exact::Slot<'a, K, Node<V, N>, Heads<N>, P>,
        side: &'a mut S,
    ) -> (entry::raw::Slot<'a, K, V, N, P>, Self) {
        let index = seat.position().get();
        (entry::raw::Slot { seat }, Self::new(side, index))
    }

    pub fn occupied<K: exact::Index, V, const N: usize>(
        table: &'a mut Table<K, V, N, S>,
        key: K,
    ) -> Option<(Occupied<'a, K, V, N>, Self)> {
        let seat = table.values.occupied(key)?;
        Some(Self::selected(seat, &mut table.side))
    }

    pub fn scan<K: exact::Index, V, const N: usize>(
        table: &'a mut Table<K, V, N, S>,
        indices: impl Iterator<Item = usize>,
    ) -> Option<(Occupied<'a, K, V, N>, Self)> {
        let seat = table.values.scan(indices)?;
        Some(Self::selected(seat, &mut table.side))
    }

    pub fn front<K: exact::Index, V, const N: usize>(
        table: &'a mut Table<K, V, N, S>,
        lane: Index<N>,
    ) -> Option<(Occupied<'a, K, V, N>, Self)> {
        let index = lane.get(&table.values.head().0).first()?;
        Some(Self::adopt(unsafe {
            depot::raw::Proof::initialized((table, index))
        }))
    }

    pub fn adopt<K: exact::Index, V, const N: usize>(
        live: Live<&'a mut Table<K, V, N, S>, links::Index>,
    ) -> (Occupied<'a, K, V, N>, Self) {
        let (table, index) = live.into_inner();
        let seat = exact::Table::adopt(unsafe {
            depot::raw::Proof::initialized((&mut table.values, index.get()))
        });
        Self::selected(seat, &mut table.side)
    }

    pub fn entry<K: exact::Index, V, const N: usize>(
        table: &'a mut Table<K, V, N, S>,
        key: K,
    ) -> Result<(Found<'a, K, V, N>, Self), exact::Refusal<K>> {
        Ok(match table.values.entry(key)? {
            map::Entry::Occupied(seat) => {
                let (slot, position) = Self::selected(seat, &mut table.side);
                (map::Entry::Occupied(slot), position)
            }
            map::Entry::Vacant(seat) => {
                let (slot, position) = Self::selected(seat, &mut table.side);
                (map::Entry::Vacant(slot), position)
            }
        })
    }
}
