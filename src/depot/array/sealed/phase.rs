use crate::{base::marker::ThreadBound, depot::array};
use std::{
    mem::{self, ManuallyDrop, MaybeUninit},
    pin::Pin,
};

enum State {
    Vacant,
    Live,
    Registered,
    Staged,
}

union Value<F, T> {
    empty: (),
    live: ManuallyDrop<F>,
    staged: ManuallyDrop<T>,
}

pub struct Phase<F, T> {
    value: Value<F, T>,
    state: State,
    _bound: ThreadBound,
}

pub enum Selection<'a, F, T> {
    Vacant,
    Live(Live<'a, F, T>),
    Staged(Staged<'a, F, T>),
}

pub struct Live<'a, F, T>(&'a mut Phase<F, T>);

pub struct Staged<'a, F, T>(&'a mut Phase<F, T>);

pub struct Phases<F, T, K, const N: usize> {
    entries: [Phase<F, T>; N],
    keys: [MaybeUninit<K>; N],
    len: array::Len<N>,
    next: array::Len<N>,
    left: u32,
}

pub struct Fresh<'a, F, T, K, const N: usize> {
    job: Detached<'a, F, T>,
    key: &'a mut MaybeUninit<K>,
    position: array::Vacancy<N>,
    next: &'a mut array::Len<N>,
}

pub struct Registered<'a, F, T, K> {
    job: Detached<'a, F, T>,
    key: &'a mut MaybeUninit<K>,
}

pub struct Detached<'a, F, T> {
    live: Live<'a, F, T>,
    left: &'a mut u32,
}

pub struct Outputs<'a, F, T, const N: usize> {
    entries: &'a mut [Phase<F, T>; N],
    len: &'a mut array::Len<N>,
}

impl<F, T> Phase<F, T> {
    const EMPTY: Self = Self {
        value: Value { empty: () },
        state: State::Vacant,
        _bound: ThreadBound::NEW,
    };

    pub const fn new(value: F) -> Self {
        Self {
            value: Value {
                live: ManuallyDrop::new(value),
            },
            state: State::Live,
            _bound: ThreadBound::NEW,
        }
    }

    pub fn select(self: Pin<&mut Self>) -> Selection<'_, F, T> {
        let this = unsafe { self.get_unchecked_mut() };
        match this.state {
            State::Vacant => Selection::Vacant,
            State::Live | State::Registered => Selection::Live(Live(this)),
            State::Staged => Selection::Staged(Staged(this)),
        }
    }

    fn release(&mut self) {
        self.state = State::Vacant;
        unsafe { ManuallyDrop::drop(&mut self.value.live) };
    }

    fn registered(&mut self) -> Option<Live<'_, F, T>> {
        match self.state {
            State::Registered => Some(Live(self)),
            _ => None,
        }
    }
}

impl<F, T> Drop for Phase<F, T> {
    fn drop(&mut self) {
        match self.state {
            State::Vacant => {}
            State::Live | State::Registered => self.release(),
            State::Staged => unsafe { ManuallyDrop::drop(&mut self.value.staged) },
        }
    }
}

impl<'a, F, T> Live<'a, F, T> {
    pub fn pin(&mut self) -> Pin<&mut F> {
        unsafe { Pin::new_unchecked(&mut *self.0.value.live) }
    }

    pub fn complete(self, value: T) -> Staged<'a, F, T> {
        self.0.release();
        self.0.value.staged = ManuallyDrop::new(value);
        self.0.state = State::Staged;
        Staged(self.0)
    }

    fn detach<K>(&mut self, key: &mut MaybeUninit<K>) -> K {
        self.0.state = State::Live;
        unsafe { key.assume_init_read() }
    }

    pub fn discard(self) {
        self.0.release();
    }
}

impl<F, T> Staged<'_, F, T> {
    pub fn take(self) -> T {
        self.0.state = State::Vacant;
        unsafe { ManuallyDrop::take(&mut self.0.value.staged) }
    }
}

impl<F, T, K, const N: usize> Default for Phases<F, T, K, N> {
    fn default() -> Self {
        Self::table([const { Phase::EMPTY }; N], array::Len::ZERO)
    }
}

impl<F, T, K, const N: usize> Phases<F, T, K, N> {
    fn table(entries: [Phase<F, T>; N], len: array::Len<N>) -> Self {
        Self {
            entries,
            keys: [const { MaybeUninit::uninit() }; N],
            len,
            next: array::Len::ZERO,
            left: len.get() as u32,
        }
    }

    pub fn from_map<P>(input: [P; N], mut make: impl FnMut(P) -> F) -> Self {
        Self::table(input.map(|item| Phase::new(make(item))), array::Len::MAX)
    }

    pub fn from_fn(mut make: impl FnMut(array::Vacancy<N>) -> F) -> Self {
        Self::table(
            array::Vacancy::build(|slot| Phase::new(make(slot))),
            array::Len::MAX,
        )
    }

    pub fn try_push(&mut self, value: F) -> Result<(), F> {
        if !self.next.is_empty() {
            return Err(value);
        }
        let Some(position) = self.len.vacancy() else {
            return Err(value);
        };
        let slot = position.get_mut(&mut self.entries);
        slot.value.live = ManuallyDrop::new(value);
        slot.state = State::Live;
        self.len = position.commit();
        self.left = self.len.get() as u32;
        Ok(())
    }

    fn project(self: Pin<&mut Self>) -> &mut Self {
        unsafe { self.get_unchecked_mut() }
    }

    pub fn fresh(self: Pin<&mut Self>) -> Option<Fresh<'_, F, T, K, N>> {
        let this = self.project();
        if this.next >= this.len {
            return None;
        }
        let position = this.next.slot();
        Some(Fresh {
            job: Detached {
                live: Live(position.get_mut(&mut this.entries)),
                left: &mut this.left,
            },
            key: position.get_mut(&mut this.keys),
            position,
            next: &mut this.next,
        })
    }

    pub fn registered(
        self: Pin<&mut Self>,
        position: array::Vacancy<N>,
    ) -> Option<Registered<'_, F, T, K>> {
        let this = self.project();
        Some(Registered {
            job: Detached {
                live: position.get_mut(&mut this.entries).registered()?,
                left: &mut this.left,
            },
            key: position.get_mut(&mut this.keys),
        })
    }

    pub fn drain(self: Pin<&mut Self>) -> impl Iterator<Item = (K, Live<'_, F, T>)> {
        let this = self.project();
        this.next
            .prefix_mut(&mut this.entries)
            .iter_mut()
            .zip(this.next.prefix_mut(&mut this.keys))
            .filter_map(|(entry, key)| {
                let mut live = entry.registered()?;
                Some((live.detach(key), live))
            })
    }

    pub fn completed(self: Pin<&mut Self>) -> Option<Outputs<'_, F, T, N>> {
        let this = self.project();
        if this.left != 0 {
            return None;
        }
        Some(Outputs {
            entries: &mut this.entries,
            len: &mut this.len,
        })
    }
}

impl<F, T, K, const N: usize> Drop for Phases<F, T, K, N> {
    fn drop(&mut self) {
        if mem::needs_drop::<K>() {
            for position in self.next.positions() {
                if position.get_mut(&mut self.entries).registered().is_some() {
                    unsafe { position.get_mut(&mut self.keys).assume_init_drop() };
                }
            }
        }
    }
}

impl<F, T, K, const N: usize> Fresh<'_, F, T, K, N> {
    pub fn position(&self) -> &array::Vacancy<N> {
        &self.position
    }

    pub fn pin(&mut self) -> Pin<&mut F> {
        self.job.live.pin()
    }

    pub fn pending(self, key: K) {
        self.key.write(key);
        self.job.live.0.state = State::Registered;
        *self.next = self.position.commit();
    }

    pub fn complete(self, output: T) {
        *self.next = self.position.commit();
        self.job.complete(output);
    }
}

impl<'a, F, T, K> Registered<'a, F, T, K> {
    pub fn key(&self) -> &K {
        unsafe { self.key.assume_init_ref() }
    }

    pub fn pin(&mut self) -> Pin<&mut F> {
        self.job.live.pin()
    }

    pub fn detach(mut self) -> (K, Detached<'a, F, T>) {
        (self.job.live.detach(self.key), self.job)
    }
}

impl<F, T> Detached<'_, F, T> {
    pub fn complete(self, output: T) {
        self.live.complete(output);
        *self.left -= 1;
    }
}

impl<F, T, const N: usize> Outputs<'_, F, T, N> {
    pub fn take(self) -> array::IntoIter<T, N> {
        let mut output = array::Vec::new();
        let mut fill = output.fill(*self.len);
        while let Some((position, slot)) = fill.row() {
            slot.insert(Staged(position.get_mut(self.entries)).take());
        }
        *self.len = array::Len::ZERO;
        output.into_iter()
    }
}
