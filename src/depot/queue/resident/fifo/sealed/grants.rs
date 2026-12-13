use std::{cell::Cell, marker::PhantomData, mem, ops::ControlFlow};

use crate::{
    alloc,
    base::num::{Generation, Step},
    depot::{
        self, capacity,
        queue::{
            links,
            resident::{self, sealed::Rows},
        },
    },
};

struct Wait<G, V> {
    key: Cell<mem::MaybeUninit<G>>,
    value: Cell<mem::MaybeUninit<V>>,
}

impl<G, V> Default for Wait<G, V> {
    fn default() -> Self {
        Self {
            key: alloc::Blank::BLANK,
            value: alloc::Blank::BLANK,
        }
    }
}

/// A single FIFO with one generation per linked or parked slot.
#[repr(transparent)]
pub struct Grants<G: Copy, I: depot::raw::Compact, V = ()> {
    slots: Rows<Wait<G, V>>,
    domain: PhantomData<Cell<I>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Gone,
    Waiting,
    Granted,
    Stale,
}

pub struct Permit<'a, G, V> {
    slots: &'a Rows<Wait<G, V>>,
    node: resident::raw::View<'a, Wait<G, V>>,
}

pub struct Vacant<'a, G, V>(Permit<'a, G, V>);

pub struct Head<'a, G, V>(Permit<'a, G, V>);

impl<G: Copy, I: depot::raw::Compact, V> Grants<G, I, V> {
    pub fn try_new(capacity: usize) -> Result<Self, alloc::Error> {
        let count = capacity::Count::try_index(capacity, I::MAX as usize, alloc::Error::Overflow)?;
        Ok(Self {
            slots: Rows::try_new::<false>(count)?,
            domain: PhantomData,
        })
    }

    pub fn capacity(&self) -> capacity::Count {
        *self.slots.entries.extent()
    }

    fn selected(&self, index: I) -> Option<links::Index> {
        links::Index::within(index.into_raw() as usize, self.capacity().raw())
    }

    pub fn permit(&mut self, index: I) -> Option<Permit<'_, G, V>> {
        Some(Permit::at(&self.slots, self.selected(index)?))
    }

    pub fn front(&mut self) -> Option<Head<'_, G, V>> {
        let index = self.slots.entries.state().first()?;
        Some(Head(Permit::at(&self.slots, index)))
    }
}

impl<G: Copy, I: depot::raw::Compact, V> Drop for Grants<G, I, V> {
    fn drop(&mut self) {
        if mem::needs_drop::<V>() {
            for (index, node) in self.slots.entries.iter().enumerate() {
                if let Some(next) = node.hook().next_index()
                    && next.get() == index
                {
                    unsafe { (*node.value.as_ptr()).assume_init_drop() };
                }
            }
        }
    }
}

impl<'a, G: Copy, I: depot::raw::Compact, V>
    From<depot::raw::Proof<(&'a mut Grants<G, I, V>, links::Index), capacity::Physical>>
    for Permit<'a, G, V>
{
    fn from(
        source: depot::raw::Proof<(&'a mut Grants<G, I, V>, links::Index), capacity::Physical>,
    ) -> Self {
        let (owner, index) = source.into_inner();
        Self::at(&owner.slots, index)
    }
}

impl<'a, G: Copy, V> Permit<'a, G, V> {
    fn at(slots: &'a Rows<Wait<G, V>>, index: links::Index) -> Self {
        Self {
            slots,
            node: slots.view(index),
        }
    }

    fn key(&self) -> G {
        unsafe { self.node.key.get().assume_init() }
    }

    fn unpark(&self) -> Option<V> {
        self.node.try_unpark()?;
        Some(unsafe { (*self.node.value.as_ptr()).assume_init_read() })
    }
}

impl<'a, G: Copy + Eq, V> Permit<'a, G, V> {
    pub fn claim(self, key: G) -> ControlFlow<Option<V>, Vacant<'a, G, V>> {
        let index = *self.node.key();
        if index.is_linked(self.node.hook()) {
            if self.key() != key {
                self.node.key.set(mem::MaybeUninit::new(key));
                unsafe {
                    self.slots.entries.state().rotate::<0, _>(
                        self.slots.entries.as_ref(),
                        index,
                        self.node.hook(),
                        false,
                    )
                };
            }
            ControlFlow::Break(None)
        } else if let Some(value) = self.unpark() {
            ControlFlow::Break(Some(value))
        } else {
            ControlFlow::Continue(Vacant(self))
        }
    }

    fn vacant<const CANCEL: bool>(self, key: G) -> Result<Vacant<'a, G, V>, (State, Option<V>)> {
        if self.node.hook().is_vacant(self.node.key().get()) {
            return Ok(Vacant(self));
        }
        if self.key() != key {
            return Err((State::Stale, None));
        }
        if let Some(value) = self.unpark() {
            return Err((State::Granted, Some(value)));
        }
        if CANCEL {
            self.slots.detach::<false>(&self.node).idle();
        }
        Err((State::Waiting, None))
    }

    pub fn cancel(self, key: G) -> Option<V> {
        self.vacant::<true>(key).err()?.1
    }
}

impl<G, V> Vacant<'_, G, V> {
    pub fn arm(self, key: G) {
        let Permit { slots, node } = self.0;
        node.key.set(mem::MaybeUninit::new(key));
        slots.append(&node);
    }
}

impl<G: Copy, V> Head<'_, G, V> {
    pub fn key(&self) -> G {
        self.0.key()
    }

    pub fn discard(self) {
        self.0.slots.detach::<true>(&self.0.node).idle();
    }

    pub fn park(self, value: V) {
        self.0.node.value.set(mem::MaybeUninit::new(value));
        self.0.slots.detach::<true>(&self.0.node).park();
    }
}

impl<G: Step, I: depot::raw::Compact> Grants<G, I> {
    /// Only an initially vacant hook can be armed. A parked match consumes its grant.
    pub fn arm(&self, index: I, epoch: G) -> Result<(), State> {
        self.vacant::<false>(index, epoch)?.arm(epoch);
        Ok(())
    }

    pub fn cancel(&self, index: I, epoch: G) -> State {
        self.vacant::<true>(index, epoch)
            .err()
            .unwrap_or(State::Gone)
    }

    pub fn take(&self, index: I, epoch: G) -> State {
        self.vacant::<false>(index, epoch)
            .err()
            .unwrap_or(State::Gone)
    }

    fn vacant<const CANCEL: bool>(&self, index: I, epoch: G) -> Result<Vacant<'_, G, ()>, State> {
        let index = self.selected(index).ok_or(State::Stale)?;
        match Permit::at(&self.slots, index).vacant::<CANCEL>(epoch) {
            Ok(vacant) => Ok(vacant),
            Err((state, _)) => Err(state),
        }
    }

    /// Parks the oldest registration, returning only its identity and generation.
    pub fn grant_one(&self) -> Option<(I, G)> {
        let index = self.slots.entries.state().first()?;
        let head = Head(Permit::at(&self.slots, index));
        let index = unsafe { I::from_raw(index.raw()) };
        let key = head.key();
        head.park(());
        Some((index, key))
    }
}

const _: () = {
    assert!(mem::size_of::<Grants<Generation, u32>>() == 3 * mem::size_of::<usize>());
    assert!(mem::align_of::<Grants<Generation, u32>>() == mem::align_of::<usize>());
};
