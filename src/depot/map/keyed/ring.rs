use std::mem;

use crate::depot::map::{
    Entry,
    keyed::{
        Cell, Cells, Full, Key, Probe, Store, Tally, inline,
        sealed::cells::{At, Lane, Spot},
    },
};

pub trait Serial<T>: Probe<T> {
    fn ordinal(self) -> u64;
}

#[repr(C)]
pub struct Ring<V, F, S: Store<Option<V>>, N = u32> {
    seated: N,
    front: Cells<F>,
    rest: inline::Table<V, S>,
}

pub struct Occupied<'a, V> {
    len: &'a mut u32,
    held: Spot<'a, V, V>,
    lodge: Lodge,
}

pub struct Vacant<'a, V, Q> {
    len: &'a mut u32,
    free: Spot<'a, V, Option<V>>,
    key: Q,
    lodge: Lodge,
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

    pub fn get<Q: Serial<V>>(&self, key: Q) -> Option<&V> {
        match self.front.thin().open(key.ordinal() as usize) {
            Entry::Occupied(seen) if key.same(seen.cell).is_some() => Some(seen.cell),
            _ if self.rest.is_empty() => None,
            _ => self.rest.get(key),
        }
    }

    pub fn get_mut<Q: Serial<V>>(&mut self, key: Q) -> Option<&mut V> {
        match self.front.wide().open(key.ordinal() as usize) {
            Entry::Occupied(held) if key.same(held.get()).is_some() => Some(held.detach()),
            _ if self.rest.is_empty() => None,
            _ => self.rest.get_mut(key),
        }
    }
}

impl<V: Cell, F: Store<Option<V>>, S: Store<Option<V>>> Ring<V, F, S, ()> {
    pub(in crate::depot::map::keyed) fn seek<Q: Serial<V> + Key<V>>(
        &mut self,
        key: Q,
    ) -> Result<Entry<&mut V, Place>, Full> {
        match self.front.wide().open(key.ordinal() as usize) {
            Entry::Occupied(held) if key.same(held.get()).is_some() => {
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

    pub(in crate::depot::map::keyed) fn cut<Q: Serial<V>>(&mut self, key: Q) -> V {
        match self.front.wide().open(key.ordinal() as usize) {
            Entry::Occupied(held) if key.same(held.get()).is_some() => held.take().0,
            _ => self.rest.locate(key).into_inner(),
        }
    }

    pub fn remove<Q: Serial<V>>(&mut self, key: Q) -> Option<V> {
        match self.front.wide().open(key.ordinal() as usize) {
            Entry::Occupied(held) if key.same(held.get()).is_some() => Some(held.take().0),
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

    pub fn occupied<Q: Serial<V>>(&mut self, key: Q) -> Option<Occupied<'_, V>> {
        match self.front.wide().open(key.ordinal() as usize) {
            Entry::Occupied(held) if key.same(held.get()).is_some() => Some(Occupied {
                len: &mut self.seated,
                held,
                lodge: Lodge::Front,
            }),
            _ if self.rest.is_empty() => None,
            _ => {
                let found = self.rest.occupied(key)?;
                Some(Occupied {
                    len: found.len,
                    held: found.held,
                    lodge: Lodge::Rest,
                })
            }
        }
    }

    pub fn entry<Q: Serial<V> + Key<V>>(&mut self, key: Q) -> Result<Found<'_, V, Q>, Full> {
        match self.front.wide().open(key.ordinal() as usize) {
            Entry::Occupied(held) if key.same(held.get()).is_some() => {
                Ok(Entry::Occupied(Occupied {
                    len: &mut self.seated,
                    held,
                    lodge: Lodge::Front,
                }))
            }
            Entry::Occupied(_) => match self.rest.entry(key)? {
                Entry::Occupied(found) => Ok(Entry::Occupied(Occupied {
                    len: found.len,
                    held: found.held,
                    lodge: Lodge::Rest,
                })),
                Entry::Vacant(place) => Ok(Entry::Vacant(Vacant {
                    len: place.len,
                    free: place.free,
                    key,
                    lodge: Lodge::Rest,
                })),
            },
            Entry::Vacant(free) => {
                if !self.rest.is_empty()
                    && let Some(found) = self.rest.occupied(key)
                {
                    return Ok(Entry::Occupied(Occupied {
                        len: found.len,
                        held: found.held,
                        lodge: Lodge::Rest,
                    }));
                }
                Ok(Entry::Vacant(Vacant {
                    len: &mut self.seated,
                    free,
                    key,
                    lodge: Lodge::Front,
                }))
            }
        }
    }

    pub fn remove<Q: Serial<V>>(&mut self, key: Q) -> Option<V> {
        Some(self.occupied(key)?.into_inner())
    }
}

impl<'a, V: Cell> Occupied<'a, V> {
    pub fn get(&self) -> &V {
        self.held.get()
    }

    pub fn get_mut(&mut self) -> &mut V {
        self.held.get_mut()
    }

    pub fn detach(self) -> &'a mut V {
        self.held.detach()
    }

    pub fn into_inner(self) -> V {
        *self.len -= 1;
        match self.lodge {
            Lodge::Front => self.held.take().0,
            Lodge::Rest => self.held.close().0,
        }
    }

    pub fn clear(self) {
        *self.len -= 1;
        let (lane, hole) = self.held.wipe();
        match self.lodge {
            Lodge::Front => {}
            Lodge::Rest => {
                lane.mend(hole);
            }
        }
    }
}

impl<'a, V: Cell, Q: Key<V>> Vacant<'a, V, Q> {
    pub fn key(&self) -> Q {
        self.key
    }

    pub fn insert(self, rest: Q::Rest) -> Occupied<'a, V> {
        *self.len += 1;
        Occupied {
            len: self.len,
            held: self.free.fill(self.key.make(rest)),
            lodge: self.lodge,
        }
    }
}
