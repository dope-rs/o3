use std::{
    marker::PhantomData,
    mem,
    ptr::{self, NonNull},
};

use crate::depot::{
    self, array,
    capacity::{Limit, Physical},
    heap::{self, keyed},
    map::Entry,
    queue::{links, tagged},
};

type Heads = [links::raw::Chain; 2];
type Lane = array::Index<2>;

struct Node<T> {
    value: T,
    hook: tagged::raw::Hook,
}

impl<T> Node<T> {
    fn value(&self) -> &T {
        &self.value
    }

    fn value_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

pub struct Queues<P: Copy + Ord, T, const MAX: usize> {
    rows: keyed::Storage<links::Index, P, Node<T>, NonNull<Node<T>>, Limit<MAX>, false>,
    heads: Heads,
}

pub struct Selected<'a, P, T, const MAX: usize, I = PhantomData<Physical>> {
    row: keyed::raw::Row<'a, links::Index, P, Node<T>, NonNull<Node<T>>, I, Limit<MAX>, false>,
    heads: &'a Heads,
}

impl<P: Copy + Ord, T, const MAX: usize> Queues<P, T, MAX> {
    pub fn try_new(capacity: Limit<MAX>, priority: P) -> Result<Self, heap::Error<Limit<MAX>>>
    where
        T: From<links::Index>,
    {
        let domain = tagged::Domain::<Heads, _>::new(capacity);
        let mut memory = heap::raw::Capacity::try_new(domain.capacity())?.try_allocate()?;
        let (entries, spots, rows, _) = memory.planes_mut();
        let len = entries.len() as u32;
        let slots = entries.iter_mut().zip(spots).zip(rows.iter_mut());
        for (key, ((entry, position), row)) in links::Index::positions(0..len).zip(slots) {
            entry.write((key, priority));
            position.write(key.raw());
            row.write(Node {
                value: T::from(key),
                hook: tagged::raw::Hook::new(key),
            });
        }
        let values = NonNull::from(rows).cast();
        Ok(Self {
            rows: unsafe { memory.finish(len, values) },
            heads: Heads::default(),
        })
    }

    pub fn first(&self) -> Option<(links::Index, P)> {
        unsafe { self.rows.heap_first() }.copied()
    }

    pub fn clear(&mut self) -> u32 {
        mem::take(&mut self.rows.state)
    }

    pub fn get(&self, index: usize) -> Option<&T> {
        self.rows.values().get(index).map(Node::value)
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        self.rows.values_mut().get_mut(index).map(Node::value_mut)
    }

    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.rows.values().iter().map(Node::value)
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.rows.values_mut().iter_mut().map(Node::value_mut)
    }

    pub fn occupied(&mut self, key: links::Index) -> Option<Selected<'_, P, T, MAX, u32>> {
        let Entry::Occupied(row) = keyed::raw::Row::select::<true>(&mut self.rows, key).ok()?
        else {
            return None;
        };
        Some(Selected {
            row,
            heads: &self.heads,
        })
    }

    pub fn vacant(&mut self, key: links::Index) -> Option<Selected<'_, P, T, MAX, ()>> {
        let Entry::Vacant(row) = keyed::raw::Row::select::<true>(&mut self.rows, key).ok()? else {
            return None;
        };
        Some(Selected {
            row,
            heads: &self.heads,
        })
    }

    unsafe fn physical(&mut self, key: links::Index) -> Selected<'_, P, T, MAX> {
        Selected {
            row: keyed::raw::Row {
                block: &mut self.rows,
                key,
                index: PhantomData,
            },
            heads: &self.heads,
        }
    }

    pub fn select(&mut self, key: links::Index) -> Option<Selected<'_, P, T, MAX>> {
        self.rows.values().get(key.get())?;
        Some(unsafe { self.physical(key) })
    }

    pub fn is_empty(&self, lane: Lane) -> bool {
        lane.get(&self.heads).is_empty()
    }

    pub fn pop_front(&mut self, lane: Lane) -> Option<(links::Index, &mut T)> {
        let key = lane.get(&self.heads).first()?;
        let selected = unsafe { self.physical(key) };
        let endpoint = links::Index::from(lane.position()).endpoint();
        unsafe {
            depot::raw::TagStore::hook(&selected, key).unlink_front(&selected, endpoint, key);
        }
        Some((key, &mut selected.row.into_inner().value))
    }
}

impl<P: Copy + Ord, T, const MAX: usize> Drop for Queues<P, T, MAX> {
    fn drop(&mut self) {
        unsafe { ptr::drop_in_place(self.rows.values_mut()) };
    }
}

unsafe impl<P, T, const MAX: usize, I> depot::raw::TagStore for Selected<'_, P, T, MAX, I> {
    type Head = links::raw::Chain;
    type Heads = Heads;

    fn heads(&self) -> &Heads {
        self.heads
    }

    unsafe fn hook(&self, key: links::Index) -> &tagged::raw::Hook {
        &unsafe { self.row.block.values().get_unchecked(key.get()) }.hook
    }
}

impl<P, T, const MAX: usize, I> Selected<'_, P, T, MAX, I> {
    pub fn resident(&mut self) -> &mut T {
        &mut self.row.resident().value
    }

    pub fn move_to_back(&mut self, lane: Lane) {
        let key = self.row.key;
        let endpoint = links::Index::from(lane.position()).endpoint();
        unsafe {
            let hook = depot::raw::TagStore::hook(self, key);
            if hook.is_linked(key) {
                hook.bypass(self);
            }
            hook.push::<false, _>(self, endpoint, key);
        }
    }
}

impl<P: Ord, T, const MAX: usize> Selected<'_, P, T, MAX, ()> {
    pub fn insert(self, priority: P) {
        self.row.insert(priority);
    }
}

impl<P: Ord, T, const MAX: usize> Selected<'_, P, T, MAX, u32> {
    pub fn replace(self, priority: P) {
        self.row.replace(priority);
    }

    pub fn remove(self) {
        self.row.remove();
    }
}
