use std::mem;

use crate::{
    alloc::{self, array},
    base::marker::ThreadBound,
    depot::{
        self, Bounds,
        array::Index,
        queue::{
            indexed::lanes::Value,
            links,
            tagged::{self, entry},
        },
    },
    mem::slot,
};

type Heads<const N: usize> = [links::raw::Chain; N];
type Block<T, C, const N: usize> =
    array::raw::Block<Value<T>, tagged::Domain<Heads<N>, C>, Heads<N>>;

#[repr(transparent)]
pub struct Fixed<T, C: depot::raw::Count, const N: usize> {
    block: Block<T, C, N>,
    _bound: ThreadBound,
}

struct Place<'a, T, C: depot::raw::Count, const N: usize> {
    block: &'a Block<T, C, N>,
    node: &'a Value<T>,
    index: links::Index,
}

pub struct Vacant<'a, T, C: depot::raw::Count, const N: usize> {
    place: Place<'a, T, C, N>,
    lane: Index<N>,
}

pub struct Member<'a, T, C: depot::raw::Count, const N: usize, P = ()> {
    place: Place<'a, T, C, N>,
    lane: P,
}

impl<T, C: depot::raw::Count, const N: usize> Fixed<T, C, N> {
    pub fn try_new(capacity: C) -> Result<Self, alloc::Error> {
        let () = Index::<N>::VALID;
        Ok(Self {
            block: tagged::Domain::<Heads<N>, C>::new(capacity).allocate()?,
            _bound: ThreadBound::NEW,
        })
    }

    pub fn is_empty(&self, lane: Index<N>) -> bool {
        lane.get(self.block.state()).is_empty()
    }

    fn place(&self, index: links::Index) -> Option<Place<'_, T, C, N>> {
        Some(Place {
            block: &self.block,
            node: self.block.get(index.get())?,
            index,
        })
    }

    pub fn try_vacant(
        &mut self,
        index: links::Index,
        lane: Index<N>,
    ) -> Result<Vacant<'_, T, C, N>, entry::Error<C>> {
        let Some(place) = self.place(index) else {
            return Err(entry::Error::Index(Bounds {
                index,
                capacity: self.block.extent().capacity(),
            }));
        };
        place.node.hook.check(index)?;
        Ok(Vacant { place, lane })
    }

    pub fn linked(&mut self, index: links::Index) -> Option<Member<'_, T, C, N>> {
        let place = self.place(index)?;
        place
            .node
            .hook
            .is_linked(index)
            .then_some(Member { place, lane: () })
    }

    pub fn front(&mut self, lane: Index<N>) -> Result<Member<'_, T, C, N, Index<N>>, &mut Self> {
        let Some(index) = lane.get(self.block.state()).first() else {
            return Err(self);
        };
        let place = Place {
            block: &self.block,
            // SAFETY: this head lists only initialized nodes in the same fixed block.
            node: unsafe { self.block.get_unchecked(index.get()) },
            index,
        };
        Ok(Member { place, lane })
    }
}

impl<T, C: depot::raw::Count, const N: usize> Vacant<'_, T, C, N> {
    pub fn push_back(self, value: T) {
        let Place { block, node, index } = self.place;
        let endpoint = links::Index::from(self.lane.position()).endpoint();
        // SAFETY: the exclusive selection retained this detached node and its destination.
        unsafe {
            (*node.value.get()).write(value);
            node.hook.push::<false, _>(block, endpoint, index);
        }
    }
}

impl<'a, T, C: depot::raw::Count, const N: usize> Member<'a, T, C, N> {
    pub fn get(&self) -> &T {
        // SAFETY: membership retains the initialized payload for this short loan.
        unsafe { (*self.place.node.value.get()).assume_init_ref() }
    }

    pub fn into_payload(self) -> slot::Occupied<'a, T> {
        let Place { block, node, index } = self.place;
        // SAFETY: the exclusive member still owns its reciprocal links and live payload.
        unsafe {
            node.hook.unlink(block, index);
            slot::raw::Guard::occupied(node.value.get().cast())
        }
    }
}

impl<'a, T, C: depot::raw::Count, const N: usize> Member<'a, T, C, N, Index<N>> {
    pub fn into_payload(self) -> slot::Occupied<'a, T> {
        let Place { block, node, index } = self.place;
        let endpoint = links::Index::from(self.lane.position()).endpoint();
        let head = self.lane.get(block.state());
        // SAFETY: the selected head cannot change until this member transfers its payload.
        unsafe {
            node.hook.unlink_head(block, endpoint, head, index);
            slot::raw::Guard::occupied(node.value.get().cast())
        }
    }
}

impl<T, C: depot::raw::Count, const N: usize> Drop for Fixed<T, C, N> {
    fn drop(&mut self) {
        if mem::needs_drop::<T>() {
            for lane in Index::<N>::iter() {
                while let Ok(member) = self.front(lane) {
                    drop(member.into_payload());
                }
            }
        }
    }
}
