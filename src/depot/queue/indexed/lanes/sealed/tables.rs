use std::{cell::Cell, ptr};

use crate::{
    alloc,
    depot::{
        array::Index,
        map::{
            self,
            keyed::exact::{self, phase},
        },
        queue::{indexed::lanes::entry, links},
    },
};

type Found<'a, K, V, const N: usize> = map::Entry<
    entry::raw::Slot<'a, K, V, N, phase::Occupied>,
    entry::raw::Slot<'a, K, V, N, phase::Vacant>,
>;

type Rows<K, V, const N: usize> = exact::Table<K, Node<V, N>, Heads<N>>;

pub struct Heads<const N: usize>(
    pub(in crate::depot::queue::indexed::lanes) [links::raw::Chain; N],
);

/// Key-indexed values and their exclusive FIFO membership.
pub struct Table<K: exact::Index, V, const N: usize> {
    values: Rows<K, V, N>,
}

pub struct Node<V, const N: usize> {
    pub(in crate::depot::queue::indexed::lanes) lane: Cell<Option<Index<N>>>,
    pub(in crate::depot::queue::indexed::lanes) hook: links::Hook,
    pub(in crate::depot::queue::indexed::lanes) value: V,
}

impl<const N: usize> alloc::Blank for Heads<N> {
    const BLANK: Self = Self([const { links::raw::Chain::new() }; N]);
}

unsafe impl<K: exact::Index, V, const N: usize> crate::depot::raw::Hooks
    for [exact::Row<K, Node<V, N>>]
{
    unsafe fn hook_raw(&self, index: links::Index) -> &links::Hook {
        let peer = unsafe { exact::raw::Peek::peer((self, index.get())) };
        unsafe { &*ptr::addr_of!((*peer.as_ptr()).hook) }
    }
}

unsafe fn node<K: exact::Index, V, const N: usize>(
    values: &[exact::Row<K, Node<V, N>>],
    index: links::Index,
) -> &Node<V, N> {
    unsafe { &*exact::raw::Peek::peer((values, index.get())).as_ptr() }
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
        const { assert!(N <= u8::MAX as usize) };
        Ok(Self {
            values: exact::Table::try_new(plan)?,
        })
    }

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

    pub fn at(&mut self, index: usize) -> Option<entry::raw::Slot<'_, K, V, N, phase::Occupied>> {
        Some(entry::raw::Slot {
            seat: self.values.at(index)?,
        })
    }

    pub fn entry(&mut self, key: K) -> Result<Found<'_, K, V, N>, exact::Refusal<K>> {
        Ok(match self.values.entry(key)? {
            map::Entry::Occupied(seat) => map::Entry::Occupied(entry::raw::Slot { seat }),
            map::Entry::Vacant(seat) => map::Entry::Vacant(entry::raw::Slot { seat }),
        })
    }

    pub fn occupied(&mut self, key: K) -> Option<entry::raw::Slot<'_, K, V, N, phase::Occupied>> {
        Some(entry::raw::Slot {
            seat: self.values.occupied(key)?,
        })
    }

    pub fn try_vacant(
        &mut self,
        key: K,
    ) -> Result<entry::raw::Slot<'_, K, V, N, phase::Vacant>, exact::Refusal<K>> {
        match self.values.entry(key)? {
            map::Entry::Vacant(seat) => Ok(entry::raw::Slot { seat }),
            map::Entry::Occupied(seat) => Err(exact::Refusal::Held {
                key,
                stored: seat.key(),
            }),
        }
    }

    pub fn front(
        &mut self,
        lane: Index<N>,
    ) -> Option<entry::raw::Slot<'_, K, V, N, phase::Occupied>> {
        let index = lane.get(&self.values.head().0).first()?;
        Some(entry::raw::Slot {
            seat: unsafe { exact::raw::Adopt::occupied((&mut self.values, index.get())) },
        })
    }

    pub fn back(&self, lane: Index<N>) -> Option<K> {
        let index = lane.get(&self.values.head().0).last()?;
        Some(unsafe { exact::raw::Peek::peer((self.values.rows(), index.get())) }.key())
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
