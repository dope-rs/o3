use crate::{
    proof::{capacity, outcome, range},
    store::{layout, slot, vector},
};

mod counts;
mod occupied;
mod permit;
pub use counts::Counts;
pub use occupied::Occupied;
pub use permit::Permit;

/// a key that brings its own hash
pub trait Coded {
    fn code(&self) -> u64;
}

trait Needle<K>: Coded {
    fn matches(&self, key: &K) -> bool;
}

impl<K: Eq + Coded> Needle<K> for K {
    fn matches(&self, key: &K) -> bool {
        self == key
    }
}

pub enum Entry<'a, K, V> {
    Occupied(Occupied<'a, K, V>),
    Vacant(Vacant<'a, K, V>),
}

type Limit = range::Fitted<u32, capacity::Probing>;

enum Spot<'a, K, V> {
    Occupied(Occupied<'a, K, V>),
    Vacant(Room<'a, K, V>),
    Full(Limit),
}

/// a map that has the places for all its rows from the start
pub struct Chart<K, V> {
    cells: vector::Round<(K, V)>,
    limit: Limit,
    live: u32,
}

struct Room<'a, K, V> {
    site: slot::Vacant<'a, (K, V)>,
    live: &'a mut u32,
}

pub struct Vacant<'a, K, V> {
    room: Room<'a, K, V>,
    key: K,
}

impl<K, V> Chart<K, V> {
    pub fn new(limit: Limit) -> Result<Self, layout::Starved> {
        use crate::proof::capacity::Radius;
        Ok(Self {
            cells: vector::Round::new(Radius::new(limit))?,
            limit,
            live: 0,
        })
    }

    fn walk<Q: Needle<K>>(&self, query: &Q) -> (u64, Option<&V>) {
        let mut at = query.code();
        while let Some((key, value)) = self.cells.spot(at) {
            if query.matches(key) {
                return (at, Some(value));
            }
            at = at.wrapping_add(1);
        }
        (at, None)
    }

    fn pick<Q: Needle<K>>(&mut self, query: &Q) -> Spot<'_, K, V> {
        let at = self.walk(query).0;
        let mask = self.cells.mask();
        let (cell, trail) = self.cells.part(at);
        let live = &mut self.live;
        match slot::Entry::at(cell) {
            slot::Entry::Occupied(site) => Spot::Occupied(Occupied {
                site,
                trail,
                live,
                at: at as usize,
                mask,
            }),
            slot::Entry::Vacant(site) if *live < self.limit.get() => {
                Spot::Vacant(Room { site, live })
            }
            slot::Entry::Vacant(_) => Spot::Full(self.limit),
        }
    }
}

impl<K: Coded + Eq, V> Chart<K, V> {
    pub fn seek(&self, key: &K) -> Option<&V> {
        self.walk(key).1
    }

    pub fn find(&mut self, key: &K) -> Option<Occupied<'_, K, V>> {
        match self.pick(key) {
            Spot::Occupied(row) => Some(row),
            Spot::Vacant(_) | Spot::Full(_) => None,
        }
    }

    pub fn entry(&mut self, key: K) -> Result<Entry<'_, K, V>, outcome::Crowded<Limit>> {
        match self.pick(&key) {
            Spot::Occupied(row) => Ok(Entry::Occupied(row)),
            Spot::Vacant(room) => Ok(Entry::Vacant(Vacant { room, key })),
            Spot::Full(cap) => Err(outcome::Crowded { cap }),
        }
    }
}

impl<'a, K, V> Room<'a, K, V> {
    fn put(self, key: K, value: V) -> &'a mut V {
        *self.live += 1;
        &mut self.site.insert((key, value)).into_mut().1
    }
}

impl<'a, K, V> Vacant<'a, K, V> {
    pub fn insert(self, value: V) -> &'a mut V {
        self.room.put(self.key, value)
    }
}

const _: () = assert!(size_of::<Chart<u32, u32>>() == 24);
