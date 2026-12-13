use std::{mem, num::NonZero};

use crate::depot::capacity::Full;
use crate::depot::map::{
    Entry,
    keyed::{
        Cell, Cells, HasSlot, Key, Probe, Store, Tally, inline,
        sealed::cells::{At, Lane},
    },
};

pub trait Serial: Copy {
    fn ordinal(self) -> u64;
}

#[repr(C)]
pub struct Ring<V, F, S: Store<Option<V>>, N = u32> {
    seated: N,
    front: Cells<F>,
    rest: inline::Table<V, S>,
}

type Occupied<'a, V> = inline::Occupied<'a, V, Count<'a>>;
type Vacant<'a, V, Q> = inline::Vacant<'a, V, Q, Count<'a>>;

pub struct Count<'a>(&'a mut u32, Lodge);

impl inline::Account for Count<'_> {
    fn count_mut(&mut self) -> Option<&mut u32> {
        Some(self.0)
    }

    fn is_direct(&self) -> bool {
        matches!(self.1, Lodge::Front)
    }
}

impl<'a, V> From<inline::Occupied<'a, V>> for Occupied<'a, V> {
    fn from(found: inline::Occupied<'a, V>) -> Self {
        Self {
            len: Count(found.len, Lodge::Rest),
            held: found.held,
        }
    }
}

#[derive(Clone, Copy)]
enum Lodge {
    Front,
    Rest,
}

#[derive(Clone, Copy)]
pub struct Place {
    at: At,
    lodge: Lodge,
}

type Found<'a, V, Q> = Entry<Occupied<'a, V>, Vacant<'a, V, Q>>;

impl<V: Cell, F: Store<Option<V>>, S: Store<Option<V>>, N: Tally> Ring<V, F, S, N> {
    pub const fn new(front: Cells<F>, rest: inline::Table<V, S>) -> Self {
        Self {
            seated: N::NONE,
            front,
            rest,
        }
    }

    pub fn rest(&self) -> &inline::Table<V, S> {
        &self.rest
    }

    pub fn rest_mut(&mut self) -> &mut inline::Table<V, S> {
        &mut self.rest
    }

    pub fn get<Q: Serial + Probe<V>>(&self, key: Q) -> Option<&V> {
        match self.front.thin().open(key.ordinal() as usize) {
            Entry::Occupied(seen) if key.same(seen.cell).is_some() => Some(seen.cell),
            _ if self.rest.is_empty() => None,
            _ => self.rest.get(key),
        }
    }

    pub fn get_mut<Q: Serial + Probe<V>>(&mut self, key: Q) -> Option<&mut V> {
        match self.front.wide().open(key.ordinal() as usize) {
            Entry::Occupied(held) if key.same(held.as_ref()).is_some() => Some(held.detach()),
            _ if self.rest.is_empty() => None,
            _ => self.rest.get_mut(key),
        }
    }
}

impl<V: Cell, F: Store<Option<V>>, S: Store<Option<V>>> Ring<V, F, S, ()> {
    pub(in crate::depot::map::keyed) fn seek<Q: Serial + Key<V>>(
        &mut self,
        key: Q,
    ) -> Result<Entry<&mut V, Place>, Full> {
        match self.front.wide().open(key.ordinal() as usize) {
            Entry::Occupied(held) if key.same(held.as_ref()).is_some() => {
                Ok(Entry::Occupied(held.detach()))
            }
            Entry::Occupied(_) => match self.rest.entry(key)? {
                Entry::Occupied(found) => Ok(Entry::Occupied(found.held.detach())),
                Entry::Vacant(place) => Ok(Entry::Vacant(Place {
                    at: place.free.at(),
                    lodge: Lodge::Rest,
                })),
            },
            Entry::Vacant(free) => {
                let at = free.at();
                if !self.rest.is_empty()
                    && let Some(found) = self.rest.occupied(key)
                {
                    return Ok(Entry::Occupied(found.held.detach()));
                }
                Ok(Entry::Vacant(Place {
                    at,
                    lodge: Lodge::Front,
                }))
            }
        }
    }

    pub(in crate::depot::map::keyed) fn seat(&mut self, place: Place, cell: V) {
        match place.lodge {
            Lodge::Front => mem::forget(self.front.wide().cell(place.at).replace(cell)),
            Lodge::Rest => self.rest.seat(place.at, cell),
        }
    }

    pub(in crate::depot::map::keyed) fn cut(&mut self, slot: NonZero<u32>)
    where
        V: HasSlot,
    {
        if let Some(held) = self.front.wide().by_slot(slot) {
            held.wipe();
        } else if !self.rest.is_empty()
            && let Some(held) = self.rest.by_slot(slot)
        {
            held.clear();
        }
    }

    pub fn remove<Q: Serial + Probe<V>>(&mut self, key: Q) -> Option<V> {
        match self.front.wide().open(key.ordinal() as usize) {
            Entry::Occupied(held) if key.same(held.as_ref()).is_some() => Some(held.take().0),
            _ if self.rest.is_empty() => None,
            _ => self.rest.remove(key),
        }
    }
}

impl<V: Cell, F: Store<Option<V>>, S: Store<Option<V>>> Ring<V, F, S> {
    pub const fn len(&self) -> usize {
        self.seated as usize + self.rest.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.seated == 0 && self.rest.is_empty()
    }

    pub fn occupied<Q: Serial + Probe<V>>(&mut self, key: Q) -> Option<Occupied<'_, V>> {
        match self.front.wide().open(key.ordinal() as usize) {
            Entry::Occupied(held) if key.same(held.as_ref()).is_some() => Some(Occupied {
                len: Count(&mut self.seated, Lodge::Front),
                held,
            }),
            _ if self.rest.is_empty() => None,
            _ => self.rest.occupied(key).map(Into::into),
        }
    }

    pub fn entry<Q: Serial + Key<V>>(&mut self, key: Q) -> Result<Found<'_, V, Q>, Full> {
        match self.front.wide().open(key.ordinal() as usize) {
            Entry::Occupied(held) if key.same(held.as_ref()).is_some() => {
                Ok(Entry::Occupied(Occupied {
                    len: Count(&mut self.seated, Lodge::Front),
                    held,
                }))
            }
            Entry::Occupied(_) => match self.rest.entry(key)? {
                Entry::Occupied(found) => Ok(Entry::Occupied(found.into())),
                Entry::Vacant(place) => Ok(Entry::Vacant(Vacant {
                    len: Count(place.len, Lodge::Rest),
                    free: place.free,
                    key,
                })),
            },
            Entry::Vacant(free) => {
                if !self.rest.is_empty()
                    && let Some(found) = self.rest.occupied(key)
                {
                    return Ok(Entry::Occupied(found.into()));
                }
                Ok(Entry::Vacant(Vacant {
                    len: Count(&mut self.seated, Lodge::Front),
                    free,
                    key,
                }))
            }
        }
    }

    pub fn remove<Q: Serial + Probe<V>>(&mut self, key: Q) -> Option<V> {
        Some(self.occupied(key)?.into_inner())
    }
}
