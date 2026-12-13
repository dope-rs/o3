use std::{
    mem::{MaybeUninit, needs_drop},
    num::NonZero,
    pin::Pin,
};

use crate::{
    base::marker::ThreadBound,
    depot::array::{self, bits::Set},
    mem::{self, slot},
};

type Index<const N: usize> = array::Index<N, NonZero<u16>>;
type Mask<const N: usize> = Set<Index<N>, N>;

#[repr(C, align(8))]
struct State<const N: usize> {
    current: Mask<N>,
    next: Mask<N>,
    live: Mask<N>,
    _bound: ThreadBound,
}

pub struct Slots<T, K, const N: usize> {
    values: [MaybeUninit<T>; N],
    keys: [mem::raw::Storage<K>; N],
    state: State<N>,
}

pub struct Vacant<'a, T, K, const N: usize> {
    slots: Pin<&'a mut Slots<T, K, N>>,
    index: Index<N>,
}

pub struct Fresh<'a, T, K, const N: usize> {
    row: Detached<'a, T, N>,
    key: &'a mut mem::raw::Storage<K>,
}

pub struct Registered<'a, T, K, const N: usize> {
    row: Detached<'a, T, N>,
    key: slot::Occupied<'a, K, (), slot::Tagged>,
}

pub struct Detached<'a, T, const N: usize> {
    state: &'a mut State<N>,
    value: &'a mut MaybeUninit<T>,
    index: Index<N>,
}

impl<T, K, const N: usize> Default for Slots<T, K, N> {
    fn default() -> Self {
        Self::new([const { MaybeUninit::uninit() }; N], Mask::EMPTY)
    }
}

impl<T, K, const N: usize> From<[T; N]> for Slots<T, K, N> {
    fn from(values: [T; N]) -> Self {
        Self::new(values.map(MaybeUninit::new), Mask::EMPTY.complement())
    }
}

impl<T, K, const N: usize> Slots<T, K, N> {
    fn new(values: [MaybeUninit<T>; N], live: Mask<N>) -> Self {
        const { assert!(N > 0) };
        Self {
            values,
            keys: [const { mem::raw::Storage::new(()) }; N],
            state: State {
                current: Mask::EMPTY,
                next: live,
                live,
                _bound: ThreadBound::NEW,
            },
        }
    }

    fn project(self: Pin<&mut Self>) -> &mut Self {
        unsafe { self.get_unchecked_mut() }
    }

    fn pair(&mut self, index: Index<N>) -> (Detached<'_, T, N>, &mut mem::raw::Storage<K>) {
        let slot = array::Vacancy::from(index);
        let row = Detached {
            state: &mut self.state,
            value: slot.get_mut(&mut self.values),
            index,
        };
        (row, slot.get_mut(&mut self.keys))
    }

    pub fn len(&self) -> array::Len<N> {
        self.state.live.len()
    }

    pub fn is_ready(&self) -> bool {
        let state = &self.state;
        !state
            .current
            .union(state.next)
            .intersect(state.live)
            .is_empty()
    }

    pub fn vacant(self: Pin<&mut Self>) -> Option<Vacant<'_, T, K, N>> {
        let state = &self.state;
        let index = state.live.union(state.next).complement().first()?;
        Some(Vacant { slots: self, index })
    }

    pub fn advance(self: Pin<&mut Self>) {
        let state = &mut self.project().state;
        if state.current.is_empty() {
            let ready = state.next.intersect(state.live);
            if !ready.is_empty() {
                state.current = ready;
                state.next = state.next.without(state.live);
            }
        }
    }

    pub fn fresh(self: Pin<&mut Self>) -> Option<Fresh<'_, T, K, N>> {
        let index = self.state.current.first()?;
        let (row, key) = self.project().pair(index);
        Some(Fresh { row, key })
    }

    pub fn registered(self: Pin<&mut Self>, index: Index<N>) -> Option<Registered<'_, T, K, N>> {
        let (row, key) = self.project().pair(index);
        Some(Registered {
            row,
            key: key.occupied()?,
        })
    }

    pub fn cancel(self: Pin<&mut Self>) -> Option<(Option<K>, Detached<'_, T, N>)> {
        self.project().take_first()
    }

    fn take_first(&mut self) -> Option<(Option<K>, Detached<'_, T, N>)> {
        let index = self.state.live.first()?;
        let (row, key) = self.pair(index);
        row.state.current.remove(index);
        Some((key.occupied().map(|key| key.take().0), row))
    }
}

impl<T, K, const N: usize> Drop for Slots<T, K, N> {
    fn drop(&mut self) {
        if needs_drop::<T>() {
            while let Some((key, row)) = self.take_first() {
                row.complete(false);
                drop(key);
            }
        }
    }
}

impl<T, K, const N: usize> Vacant<'_, T, K, N> {
    pub fn insert(self, value: T) {
        let slots = self.slots.project();
        array::Vacancy::from(self.index)
            .get_mut(&mut slots.values)
            .write(value);
        slots.state.live.insert(self.index);
        slots.state.next.insert(self.index);
    }
}

impl<T, K, const N: usize> Fresh<'_, T, K, N> {
    pub fn position(&self) -> Index<N> {
        self.row.index
    }

    pub fn pin(&mut self) -> Pin<&mut T> {
        self.row.pin()
    }

    pub fn defer(self) {
        self.row.state.current.remove(self.row.index);
        self.row.state.next.insert(self.row.index);
    }

    pub fn pending(self, key: K) {
        self.key.insert(key);
        self.row.state.current.remove(self.row.index);
    }

    pub fn complete(self, retired: bool) -> Index<N> {
        self.row.state.current.remove(self.row.index);
        self.row.complete(retired)
    }
}

impl<'a, T, K, const N: usize> Registered<'a, T, K, N> {
    pub fn key(&self) -> &K {
        self.key.get()
    }

    pub fn pin(&mut self) -> Pin<&mut T> {
        self.row.pin()
    }

    pub fn detach(self) -> (K, Detached<'a, T, N>) {
        (self.key.take().0, self.row)
    }
}

impl<T, const N: usize> Detached<'_, T, N> {
    fn pin(&mut self) -> Pin<&mut T> {
        unsafe { Pin::new_unchecked(self.value.assume_init_mut()) }
    }

    pub fn complete(self, retired: bool) -> Index<N> {
        self.state.live.remove(self.index);
        if retired {
            self.state.next.insert(self.index);
        } else {
            self.state.next.remove(self.index);
        }
        unsafe { self.value.assume_init_drop() };
        self.index
    }
}

const _: () = {
    assert!(size_of::<State<16>>() == size_of::<u64>());
    assert!(align_of::<State<16>>() == align_of::<u64>());
    assert!(size_of::<Slots<u64, NonZero<u64>, 16>>() == 33 * size_of::<u64>());
};
