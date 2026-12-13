use std::{cell::Cell, ptr};

use crate::{
    depot::{
        self,
        array::Index,
        map::keyed::exact::{
            self,
            phase::{Occupied, Vacant},
        },
        queue::{
            indexed::{
                Live,
                lanes::{self, entry, sealed::tables},
            },
            links,
        },
    },
    mem::slot,
};

mod phase;

/// One direct row and its topology retained by the original exclusive table loan.
pub struct Slot<'a, K: exact::Index + 'a, V: 'a, const N: usize, P: entry::raw::Phase> {
    pub(in crate::depot::queue::indexed::lanes) seat: entry::raw::Seat<'a, K, V, N, P>,
}

fn unlink<'s, K: exact::Index, V, const N: usize>(
    seat: &'s entry::raw::Seat<'_, K, V, N, Occupied>,
) -> Option<&'s Cell<Option<Index<N>>>> {
    let node = seat.as_ptr();
    let (current, hook) = unsafe { (&*ptr::addr_of!((*node).lane), &*ptr::addr_of!((*node).hook)) };
    let lane = current.get()?;
    let index = seat.position();
    let root = seat.root();
    let chain = lane.get(&root.head().0);
    unsafe { chain.detach_hook::<false, 0, _>(root.rows(), index, hook) };
    Some(current)
}

impl<'a, K: exact::Index, V, const N: usize, S>
    From<Live<&'a mut lanes::Table<K, V, N, S>, links::Index>> for Slot<'a, K, V, N, Occupied>
{
    fn from(source: Live<&'a mut lanes::Table<K, V, N, S>, links::Index>) -> Self {
        let (root, index) = source.into_inner();
        Self {
            seat: exact::Table::adopt(unsafe {
                depot::raw::Proof::initialized((&mut root.values, index.get()))
            }),
        }
    }
}

impl<'a, K: exact::Index, V, const N: usize> Slot<'a, K, V, N, Occupied> {
    pub fn get(&self) -> &V {
        &self.seat.get().value
    }

    pub fn get_mut(&mut self) -> &mut V {
        &mut self.seat.get_mut().value
    }

    pub fn detach(self) -> &'a mut V {
        &mut self.seat.detach().value
    }

    pub fn lane(&self) -> Option<Index<N>> {
        self.seat.get().lane.get()
    }

    pub fn move_to_back(&mut self, target: Index<N>) {
        let index = self.seat.position();
        let root = self.seat.root();
        let hooks = root.rows();
        let heads = &root.head().0;
        let node = self.seat.get();
        let queue = target.get(heads);
        let vacant = match node.lane.get() {
            Some(source) if source == target => {
                unsafe { queue.rotate(hooks, index, &node.hook, false) };
                return;
            }
            Some(source) => {
                let chain = source.get(heads);
                unsafe { chain.detach_hook::<false, 0, _>(hooks, index, &node.hook) }.0
            }
            None => unsafe { links::raw::Detached::new(&node.hook, index) },
        };
        unsafe { queue.push(hooks, vacant) };
        node.lane.set(Some(target));
    }

    pub fn move_all(&mut self, source: Index<N>, target: Index<N>) -> usize {
        let root = self.seat.root();
        tables::shift(root.rows(), &root.head().0, source, target)
    }

    pub fn idle(&mut self) {
        if let Some(lane) = unlink(&self.seat) {
            lane.set(None);
        }
    }

    pub fn into_payload(self) -> slot::Occupied<'a, V> {
        unsafe { slot::raw::Guard::occupied(self.into_uninit().as_mut_ptr().as_ptr()) }
    }

    pub fn retire(self) {
        drop(self.into_payload());
    }

    pub fn take(self) -> (V, Slot<'a, K, V, N, Vacant>) {
        let mut vacant = self.into_uninit();
        (unsafe { vacant.as_mut_ptr().read() }, vacant)
    }

    pub fn remove(self) -> V {
        self.take().0
    }
}

impl<'a, K: exact::Index, V, const N: usize> Slot<'a, K, V, N, Vacant> {
    pub fn insert(mut self, value: V) -> Slot<'a, K, V, N, Occupied> {
        unsafe {
            self.as_mut_ptr().write(value);
            self.assume_init()
        }
    }
}

impl<'a, K: exact::Index, V, const N: usize, P: entry::raw::Phase> Slot<'a, K, V, N, P> {
    pub fn key(&self) -> K {
        self.seat.key()
    }

    pub fn as_mut_ptr(&mut self) -> ptr::NonNull<V> {
        let node = self.seat.as_ptr();
        unsafe { ptr::NonNull::new_unchecked(ptr::addr_of_mut!((*node).value)) }
    }

    pub fn into_uninit(self) -> Slot<'a, K, V, N, Vacant> {
        Slot {
            seat: P::vacate(self.seat),
        }
    }

    /// # Safety
    /// This slot's payload is fully initialized without another owner or loan.
    pub unsafe fn assume_init(self) -> Slot<'a, K, V, N, Occupied> {
        Slot {
            seat: unsafe { P::publish(self.seat) },
        }
    }
}
