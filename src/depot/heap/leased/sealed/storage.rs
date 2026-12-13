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
            leased::{FIRED, FREE, IDLE, Key, Minimum, Selected, Slot, sealed::Planes},
        },
    },
};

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

pub struct Storage<P: Ord, R> {
    block: alloc::raw::Block<Layout<P, R>, Counts, Pointers<R>>,
    thread: PhantomData<ThreadBound>,
}

impl<P: Ord, R> Storage<P, R> {
    pub fn try_new(capacity: usize) -> Result<Self, alloc::Error> {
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

    pub(crate) fn reserve(&mut self, item: R) -> Option<Key> {
        let index = self.block.state.free;
        if index == FREE {
            return None;
        }
        let (states, entries) = self.block.extra_mut();
        // SAFETY: the exclusive nonempty free list owns this admitted head.
        let (next, position) = unsafe {
            let entry = entries.get_unchecked_mut(index as usize);
            let next = entry.next;
            entry.value = ManuallyDrop::new(item);
            *states.get_unchecked_mut(index as usize) = IDLE;
            (next, NonZero::new_unchecked(index + 1))
        };
        self.block.state.free = next as u32;
        Some(Key(position, ThreadBound::NEW))
    }

    /// # Safety
    /// The ticket retains a live key issued by this exact storage.
    pub(crate) unsafe fn select(&mut self, key: &Key) -> Selected<'_, P, R> {
        let slot = Slot::from_one(key.0);
        Selected {
            slot,
            phase: self.phase(slot),
            core: self,
        }
    }

    /// # Safety
    /// The consumed ticket returns its live key to its issuing storage.
    pub(crate) unsafe fn release(&mut self, key: Key) -> Option<P> {
        let slot = Slot::from_one(key.0);
        let priority = self.withdraw(self.phase(slot));
        let free = self.block.state.free;
        let (states, entries) = self.block.extra_mut();
        // SAFETY: the consumed ticket owns this resident until the slot is linked back.
        unsafe {
            let entry = entries.get_unchecked_mut(slot.into_usize());
            ManuallyDrop::drop(&mut entry.value);
            entry.next = free as usize;
            *states.get_unchecked_mut(slot.into_usize()) = FREE;
        }
        self.block.state.free = slot.get();
        priority
    }

    pub(crate) fn minimum(&mut self) -> Option<Minimum<'_, P, R>> {
        (self.block.state.len != 0).then_some(Minimum(self))
    }

    pub(crate) fn peek(&self) -> Option<&P> {
        (self.block.state.len != 0).then(|| self.priority_at(0))
    }

    fn phase(&self, slot: Slot) -> u32 {
        // SAFETY: the issuing ticket ties this live slot to the admitted extent.
        unsafe { *self.block.extra().0.get_unchecked(slot.into_usize()) }
    }

    pub(in crate::depot::heap::leased) fn resident(&self, slot: Slot) -> &R {
        // SAFETY: the selected lease or fired minimum retains its live resident.
        unsafe { &self.block.extra().1.get_unchecked(slot.into_usize()).value }
    }

    pub(in crate::depot::heap::leased) fn priority_at(&self, position: u32) -> &P {
        // SAFETY: only a retained armed position or nonempty root grants this read.
        unsafe {
            self.block
                .tail()
                .get_unchecked(position as usize)
                .assume_init_ref()
        }
    }

    pub(in crate::depot::heap::leased) fn set<const REPLACE: bool>(
        &mut self,
        slot: Slot,
        phase: u32,
        priority: P,
    ) {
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

    pub(in crate::depot::heap::leased) fn clear(&mut self, slot: Slot, phase: u32) -> Option<P> {
        let priority = self.withdraw(phase);
        self.mark(slot, IDLE);
        priority
    }

    pub(in crate::depot::heap::leased) fn fire(&mut self) -> &R {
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

impl<P: Ord, R> Drop for Storage<P, R> {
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
