use std::{
    marker::PhantomData,
    mem::{self, ManuallyDrop, MaybeUninit},
    num::NonZero,
    ops::ControlFlow,
    ptr::NonNull,
};

use crate::{
    alloc::{self, plane},
    base::marker::ThreadBound,
    depot::{
        capacity::Count,
        heap::{
            self,
            leased::{FIRED, FREE, IDLE, Key, Selected, Slot, Storage},
        },
    },
};

/// # Safety
/// The ticket retains a live key issued by this exact storage.
pub(crate) unsafe fn select<'a, P: Ord, R>(
    storage: &'a mut Storage<P, R>,
    key: &Key,
) -> Selected<'a, P, R> {
    storage.selected(key)
}

/// # Safety
/// The consumed ticket returns its live key to its issuing storage.
pub(crate) unsafe fn remove<P: Ord, R>(storage: &mut Storage<P, R>, key: Key) -> (R, Option<P>) {
    storage.0.release(key)
}

union Resident<R> {
    next: usize,
    value: ManuallyDrop<R>,
}

type Layout<P, R> = alloc::raw::Columns<Slot, MaybeUninit<P>, u32, Resident<R>, Count>;
type Pointers<R> = (NonNull<u32>, NonNull<Resident<R>>);

struct Counts {
    len: u32,
    free: u32,
}

pub(super) struct Sealed<P: Ord, R> {
    block: alloc::raw::Block<Layout<P, R>, Counts, Pointers<R>>,
    thread: PhantomData<ThreadBound>,
}

impl<P: Ord, R> Sealed<P, R> {
    pub(super) fn try_new(capacity: usize) -> Result<Self, alloc::Error> {
        if capacity > FIRED as usize {
            return Err(alloc::Overflow.into());
        }
        let layout = Layout::<P, R>::try_new(Count::new(capacity as u32))?;
        let counts = Counts {
            len: 0,
            free: if capacity == 0 { FREE } else { 0 },
        };
        let mut fill = alloc::raw::Uninit::try_new(layout)?.fill::<(plane::Extra, plane::Last)>();
        let block = loop {
            match fill.next() {
                ControlFlow::Break(full) => break full.finish(counts),
                ControlFlow::Continue(mut slot) => {
                    let next = slot.index() + 1;
                    let (state, entry) = slot.as_mut_ptr();
                    // SAFETY: the paired vacancy grants both fields. Write the link in
                    // place without constructing a potentially large resident.
                    fill = unsafe {
                        state.write(FREE);
                        (&raw mut (*entry.as_ptr()).next).write(if next == capacity {
                            FREE as usize
                        } else {
                            next
                        });
                        slot.assume()
                    };
                }
            }
        };
        Ok(Self {
            block,
            thread: PhantomData,
        })
    }

    pub(super) fn vacant(&mut self) -> Option<&mut Self> {
        (self.block.state.free != FREE).then_some(self)
    }

    pub(super) fn lease(&mut self, item: R) -> Key {
        let index = self.block.state.free;
        let (states, entries) = self.block.extra_mut();
        // SAFETY: Vacancy holds the free head exclusively through this transition.
        let (next, position) = unsafe {
            let entry = entries.get_unchecked_mut(index as usize);
            let next = entry.next;
            entry.value = ManuallyDrop::new(item);
            *states.get_unchecked_mut(index as usize) = IDLE;
            (next, NonZero::new_unchecked(index + 1))
        };
        self.block.state.free = next as u32;
        Key(position, ThreadBound::NEW)
    }

    pub(super) fn release(&mut self, key: Key) -> (R, Option<P>) {
        let slot = Slot::from_one(key.0);
        let priority = self.withdraw(self.phase(slot));
        let free = self.block.state.free;
        let (states, entries) = self.block.extra_mut();
        // SAFETY: the consumed lease owns this resident. Move it before linking
        // the union back into the free list.
        let item = unsafe {
            let entry = entries.get_unchecked_mut(slot.into_usize());
            let item = ManuallyDrop::take(&mut entry.value);
            entry.next = free as usize;
            *states.get_unchecked_mut(slot.into_usize()) = FREE;
            item
        };
        self.block.state.free = slot.get();
        (item, priority)
    }

    pub(super) fn phase(&self, slot: Slot) -> u32 {
        // SAFETY: the store brand ties this live lease to the admitted extent.
        unsafe { *self.block.extra().0.get_unchecked(slot.into_usize()) }
    }

    pub(super) fn resident(&self, slot: Slot) -> &R {
        // SAFETY: the selected lease or fired minimum retains its live resident.
        unsafe { &self.block.extra().1.get_unchecked(slot.into_usize()).value }
    }

    pub(super) fn is_nonempty(&self) -> bool {
        self.block.state.len != 0
    }

    pub(super) fn priority_at(&self, position: u32) -> &P {
        // SAFETY: only a retained armed position or nonempty root grants this read.
        unsafe {
            self.block
                .tail()
                .get_unchecked(position as usize)
                .assume_init_ref()
        }
    }

    pub(super) fn set<const REPLACE: bool>(&mut self, slot: Slot, phase: u32, priority: P) {
        use heap::raw::Source;

        let rank = heap::raw::Tied(&priority, &slot);
        if phase >= FIRED {
            let end = self.block.state.len;
            self.block.state.len = end + 1;
            let planes = self.planes(end);
            // SAFETY: an idle or fired lease leaves a spare spot at the old end.
            unsafe {
                let at = planes.rise(end, rank);
                planes.place(at, slot, priority);
            }
        } else if REPLACE {
            let planes = self.planes(self.block.state.len);
            // SAFETY: the selected armed spot is the only hole. Its identity
            // and inverse need writing only when repair moves the priority.
            unsafe {
                let current = planes.ranks.add(phase as usize);
                let old = current.read();
                let at = planes.repair(phase, rank, priority.cmp(&old));
                if at == phase {
                    current.write(priority);
                } else {
                    planes.place(at, slot, priority);
                }
            }
        }
    }

    pub(super) fn clear(&mut self, slot: Slot, phase: u32) -> Option<P> {
        let priority = self.withdraw(phase);
        self.mark(slot, IDLE);
        priority
    }

    pub(super) fn fire(&mut self) -> &R {
        let (slot, priority) = self.remove(0);
        self.mark(slot, FIRED);
        drop(priority);
        self.resident(slot)
    }

    fn mark(&mut self, slot: Slot, phase: u32) {
        // SAFETY: heap repair does not change the selected resident's identity.
        unsafe {
            *self
                .block
                .extra_mut()
                .0
                .get_unchecked_mut(slot.into_usize()) = phase
        };
    }

    fn withdraw(&mut self, phase: u32) -> Option<P> {
        (phase < FIRED).then(|| self.remove(phase).1)
    }

    fn remove(&mut self, spot: u32) -> (Slot, P) {
        use heap::raw::Source;

        self.block.state.len -= 1;
        let planes = self.planes(self.block.state.len);
        // SAFETY: the selected spot is initialized. Only a distinct last
        // member needs to settle into the shortened prefix.
        unsafe {
            let removed = planes.take(spot);
            if spot != planes.len {
                let (slot, priority) = planes.take(planes.len);
                let at = planes.settle(spot, heap::raw::Tied(&priority, &slot));
                planes.place(at, slot, priority);
            }
            removed
        }
    }

    fn planes(&mut self, len: u32) -> Planes<'_, P> {
        let states = NonNull::from(self.block.extra_mut().0).cast();
        let (_, slots, ranks) = self.block.parts_mut();
        Planes {
            slots: NonNull::from(slots).cast(),
            ranks: NonNull::from(ranks).cast(),
            states,
            len,
            loan: PhantomData,
        }
    }
}

struct Planes<'a, P> {
    slots: NonNull<Slot>,
    ranks: NonNull<P>,
    states: NonNull<u32>,
    len: u32,
    loan: PhantomData<&'a mut P>,
}

impl<P> Planes<'_, P> {
    unsafe fn take(&self, spot: u32) -> (Slot, P) {
        let index = spot as usize;
        unsafe { (self.slots.add(index).read(), self.ranks.add(index).read()) }
    }

    unsafe fn place(&self, spot: u32, slot: Slot, priority: P) {
        unsafe {
            self.slots.add(spot as usize).write(slot);
            self.ranks.add(spot as usize).write(priority);
            self.states.add(slot.into_usize()).write(spot);
        }
    }
}

impl<P: Ord> heap::raw::Source for Planes<'_, P> {
    type Rank<'a>
        = heap::raw::Tied<'a, P, &'a Slot>
    where
        Self: 'a;

    fn len(&self) -> u32 {
        self.len
    }

    unsafe fn rank(&self, spot: u32) -> Self::Rank<'_> {
        let index = spot as usize;
        unsafe {
            heap::raw::Tied(
                self.ranks.add(index).as_ref(),
                self.slots.add(index).as_ref(),
            )
        }
    }

    unsafe fn shift(&self, from: u32, to: u32) {
        // SAFETY: Source moves one member into the unique hole with its inverse.
        unsafe {
            let (slot, priority) = self.take(from);
            self.place(to, slot, priority);
        }
    }
}

impl<P: Ord, R> Drop for Sealed<P, R> {
    fn drop(&mut self) {
        if mem::needs_drop::<P>() {
            let (counts, _, ranks) = self.block.parts_mut();
            // SAFETY: exactly the prefix contains owned priorities.
            let live = unsafe { ranks.get_unchecked_mut(..counts.len as usize) };
            for rank in live.iter_mut().rev() {
                unsafe { rank.assume_init_drop() };
            }
        }
        if mem::needs_drop::<R>() {
            let (states, entries) = self.block.extra_mut();
            for (phase, entry) in states.iter().zip(entries) {
                if *phase != FREE {
                    // SAFETY: only a free union holds a link instead of its resident.
                    unsafe { ManuallyDrop::drop(&mut entry.value) };
                }
            }
        }
    }
}
