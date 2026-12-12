use std::{cell, ptr};

use crate::depot::{
    array::Index,
    map::keyed::exact::{self, phase},
    queue::{
        indexed::lanes::{self, sealed::tables},
        links,
    },
};

type Seat<'a, K, V, const N: usize, P> =
    exact::Seat<'a, K, lanes::Node<V, N>, tables::Heads<N>, P>;

fn unlink<'s, K: exact::Index, V, const N: usize>(
    seat: &'s Seat<'_, K, V, N, phase::Occupied>,
) -> Option<links::raw::Detached<'s>> {
    let node = seat.as_ptr();
    let (current, hook) =
        unsafe { (&*ptr::addr_of!((*node).lane), &*ptr::addr_of!((*node).hook)) };
    let lane = current.get()?;
    let index = unsafe { links::Index::new_usize(seat.key().index()) };
    let root = seat.root();
    let chain = lane.get(&root.head().0);
    Some(unsafe { chain.detach_hook::<false, 0, _>(root.rows(), index, hook) }.0)
}

pub trait Phase: Sized {
    const LIVE: bool;

    fn vacate<'a, K: exact::Index + 'a, V: 'a, const N: usize>(
        seat: Seat<'a, K, V, N, Self>,
    ) -> Seat<'a, K, V, N, phase::Vacant>;

    /// # Safety
    /// The payload of this seat is initialised.
    unsafe fn publish<'a, K: exact::Index + 'a, V: 'a, const N: usize>(
        seat: Seat<'a, K, V, N, Self>,
    ) -> Seat<'a, K, V, N, phase::Occupied>;
}

/// One direct row and its topology retained by the original exclusive table loan.
pub struct Slot<'a, K: exact::Index + 'a, V: 'a, const N: usize, P: Phase> {
    pub(in crate::depot::queue::indexed::lanes) seat: Seat<'a, K, V, N, P>,
}

impl Phase for phase::Occupied {
    const LIVE: bool = true;

    fn vacate<'a, K: exact::Index + 'a, V: 'a, const N: usize>(
        seat: Seat<'a, K, V, N, Self>,
    ) -> Seat<'a, K, V, N, phase::Vacant> {
        unlink(&seat);
        seat.into_uninit()
    }

    unsafe fn publish<'a, K: exact::Index + 'a, V: 'a, const N: usize>(
        seat: Seat<'a, K, V, N, Self>,
    ) -> Seat<'a, K, V, N, phase::Occupied> {
        seat
    }
}

impl Phase for phase::Vacant {
    const LIVE: bool = false;

    fn vacate<'a, K: exact::Index + 'a, V: 'a, const N: usize>(
        seat: Seat<'a, K, V, N, Self>,
    ) -> Seat<'a, K, V, N, phase::Vacant> {
        seat
    }

    unsafe fn publish<'a, K: exact::Index + 'a, V: 'a, const N: usize>(
        seat: Seat<'a, K, V, N, Self>,
    ) -> Seat<'a, K, V, N, phase::Occupied> {
        let index = unsafe { links::Index::new_usize(seat.key().index()) };
        let node = seat.as_ptr();
        unsafe {
            ptr::addr_of_mut!((*node).lane).write(cell::Cell::new(None));
            ptr::addr_of_mut!((*node).hook).write(links::Hook::new(index));
            exact::raw::Init::assume_init(seat)
        }
    }
}

impl<'a, K: exact::Index, V, const N: usize> Slot<'a, K, V, N, phase::Occupied> {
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
        let index = unsafe { links::Index::new_usize(self.seat.key().index()) };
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
        if let Some(detached) = unlink(&self.seat) {
            detached.idle();
            self.seat.get().lane.set(None);
        }
    }

    pub fn retire(self) {
        unsafe { self.into_uninit().as_mut_ptr().drop_in_place() };
    }

    pub fn remove(self) -> V {
        unsafe { self.into_uninit().as_mut_ptr().read() }
    }
}

impl<'a, K: exact::Index, V, const N: usize> Slot<'a, K, V, N, phase::Vacant> {
    pub fn insert(mut self, value: V) -> Slot<'a, K, V, N, phase::Occupied> {
        unsafe {
            self.as_mut_ptr().write(value);
            self.assume_init()
        }
    }
}

impl<'a, K: exact::Index, V, const N: usize, P: Phase> Slot<'a, K, V, N, P> {
    pub fn key(&self) -> K {
        self.seat.key()
    }

    pub fn as_mut_ptr(&mut self) -> ptr::NonNull<V> {
        let node = self.seat.as_ptr();
        unsafe { ptr::NonNull::new_unchecked(ptr::addr_of_mut!((*node).value)) }
    }

    pub fn into_uninit(self) -> Slot<'a, K, V, N, phase::Vacant> {
        Slot {
            seat: P::vacate(self.seat),
        }
    }

    /// # Safety
    /// This slot's payload is fully initialized without another owner or loan.
    pub unsafe fn assume_init(self) -> Slot<'a, K, V, N, phase::Occupied> {
        Slot {
            seat: unsafe { P::publish(self.seat) },
        }
    }
}
