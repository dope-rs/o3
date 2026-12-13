use std::{marker, mem, ptr, slice};

pub(in crate::depot) use layouts::{IndexedMeta, IndexedState};

use crate::depot::{
    arena::slab::key,
    capacity,
    queue::{indexed::slab::phase, links, tagged},
};

mod entries;
mod layouts;

const EMPTY: IndexedState = IndexedState {
    free: links::Index::END,
    initialized: 0,
    len: 0,
    available: 0,
};

mod hook;
pub(in crate::depot) use hook::IndexedHook;

pub(in crate::depot) struct IndexedBlock<
    T,
    Tag,
    const MAX: u32,
    H: IndexedHook = links::Hook,
    const N: usize = 0,
    C: crate::depot::raw::Count = capacity::Count,
> {
    allocation: ptr::NonNull<IndexedState>,
    pub(in crate::depot) metadata: ptr::NonNull<IndexedMeta<MAX, H>>,
    pub(in crate::depot) shape: tagged::Domain<[H::Head; N], C>,
    marker: marker::PhantomData<(*mut Tag, T)>,
}

impl<T, Tag, const MAX: u32, H: IndexedHook, const N: usize, C: crate::depot::raw::Count>
    IndexedBlock<T, Tag, MAX, H, N, C>
{
    const OFFSET: usize = crate::alloc::raw::Layout::<T>::offset(mem::size_of::<IndexedState>());

    pub(in crate::depot) fn try_new(
        shape: tagged::Domain<[H::Head; N], C>,
    ) -> Result<Self, crate::alloc::Error> {
        let _ = key::Generation::<MAX>::MIN;
        let count = shape.capacity().count();
        let plan = crate::alloc::raw::Recipe::try_build(IndexedState::recipe::<T, MAX, H, N>(
            count.get(),
        ))?;
        let (state, metadata) = if count.get() == 0 && N == 0 {
            (ptr::NonNull::from(&EMPTY), ptr::NonNull::dangling())
        } else {
            let fields = plan.try_allocate()?;
            let entries = fields.prior();
            let state = entries.prior().prior().root();
            let mut heads = fields.tail().cast::<[mem::MaybeUninit<H::Head>; N]>();
            // SAFETY: allocation uniquely owns the exact uninitialized IndexedState,
            // value, IndexedMeta, and lane-head regions described by plan.
            unsafe {
                state.as_ptr().write(IndexedState {
                    available: count.raw(),
                    ..EMPTY
                });
                for head in heads.as_mut() {
                    head.write(H::Head::default());
                }
            }
            (state, entries.tail())
        };
        Ok(Self {
            allocation: state,
            metadata,
            shape,
            marker: marker::PhantomData,
        })
    }

    pub(in crate::depot) fn state(&self) -> &IndexedState {
        // SAFETY: construction retains an initialized allocation or the immutable promoted EMPTY.
        unsafe { self.allocation.as_ref() }
    }

    pub(in crate::depot) unsafe fn state_mut(&mut self) -> &mut IndexedState {
        unsafe { self.allocation.as_mut() }
    }

    pub(in crate::depot) fn heads(&self) -> &[H::Head; N] {
        // SAFETY: the initialized N-head array follows the allocation's exact metadata region.
        unsafe {
            &*self
                .metadata
                .as_ptr()
                .add(self.capacity())
                .cast::<[H::Head; N]>()
        }
    }

    pub(in crate::depot) fn capacity(&self) -> usize {
        self.shape.capacity().count().get()
    }

    pub(in crate::depot) fn claim_one(&mut self) -> Option<links::Index> {
        if self.state().available == 0 {
            return None;
        }
        let mut head = [mem::MaybeUninit::uninit()];
        // SAFETY: this exclusive allocation retains an unclaimed slot.
        unsafe {
            self.claim(&mut head, &mut [[]]);
            let [index] = head;
            Some(index.assume_init())
        }
    }

    /// # Safety
    /// The exclusive block has at least K * (R + 1) available slots. Each returned slot
    /// must be published or released according to its generation and payload phase.
    pub(in crate::depot) unsafe fn claim<const K: usize, const R: usize>(
        &mut self,
        heads: &mut [mem::MaybeUninit<links::Index>; K],
        tails: &mut [[mem::MaybeUninit<links::Index>; R]; K],
    ) {
        if K != 0 {
            let count = const { capacity::run_slots::<K, R>() as u32 };
            let metadata = self.metadata;
            // SAFETY: requesting an element excludes the immutable zero-capacity block.
            let state = unsafe { self.state_mut() };
            let mut places = heads.iter_mut().chain(tails.as_flattened_mut());
            let mut fresh = count;
            while let Some(index) = links::Index::decode(state.free)
                && let Some(place) = places.next()
            {
                // SAFETY: this free-list head is initialized and detached.
                let slot = unsafe { metadata.add(index.get()).as_mut() };
                state.free = slot.hook.next();
                slot.hook = H::new(index, None);
                place.write(index);
                fresh -= 1;
            }
            if fresh != 0 {
                let end = state.initialized + fresh;
                for (index, place) in links::Index::positions(state.initialized..end).zip(places) {
                    let slot = IndexedMeta {
                        generation: key::Generation::MIN,
                        hook: H::new(index, None),
                    };
                    unsafe { metadata.add(index.get()).write(slot) };
                    place.write(index);
                }
                state.initialized = end;
            }
            state.available -= count;
        }
    }

    /// # Safety
    /// This block retains an allocated region, excluding the empty zero-lane case.
    pub(in crate::depot) unsafe fn values(&self) -> ptr::NonNull<mem::MaybeUninit<T>> {
        unsafe { self.allocation.byte_add(Self::OFFSET) }.cast()
    }

    /// # Safety
    /// This index belongs to the block's initialized metadata prefix.
    pub(in crate::depot) unsafe fn value(&self, index: links::Index) -> *mut mem::MaybeUninit<T> {
        unsafe { self.values().add(index.get()).as_ptr() }
    }

    /// # Safety
    /// This index belongs to the block's initialized metadata prefix.
    pub(in crate::depot) unsafe fn key(
        &self,
        index: links::Index,
    ) -> key::Handle<Tag, MAX, links::Index> {
        let epoch = unsafe { self.metadata.add(index.get()).as_ref() }.generation;
        key::Handle::new(index, epoch)
    }

    /// # Safety
    /// This exact metadata slot is unpublished. Its payload duty is already transferred
    /// or completed, and the retained exclusive loan prevents reuse while a payload loan remains.
    pub(in crate::depot) unsafe fn release<P: phase::State>(&mut self, index: links::Index) {
        // SAFETY: the admitted slot and allocation retain disjoint initialized metadata and state.
        let meta = unsafe { self.metadata.add(index.get()).as_mut() };
        if P::RETIRE {
            match meta.generation.checked_add(1) {
                Some(epoch) => meta.generation = epoch,
                None => {
                    meta.hook = H::new(index, Some(index));
                    return;
                }
            }
        }
        let state = unsafe { self.state_mut() };
        let next = state.free;
        meta.hook = H::new(index, links::Index::decode(next));
        state.free = index.raw();
        state.available += 1;
    }

    pub(in crate::depot) unsafe fn pair(
        &self,
        index: links::Index,
    ) -> (key::Handle<Tag, MAX, links::Index>, &T) {
        let value = unsafe { (&*self.value(index)).assume_init_ref() };
        (unsafe { self.key(index) }, value)
    }
}

// SAFETY: IndexedBlock owns one stable initialized IndexedMeta prefix; safe and unchecked
// lookup resolve the same embedded hook for every index in that prefix.
unsafe impl<T, Tag, const MAX: u32, C: crate::depot::raw::Count> crate::depot::raw::Hooks
    for IndexedBlock<T, Tag, MAX, links::Hook, 0, C>
{
    unsafe fn hook_raw(&self, index: links::Index) -> &'_ links::Hook {
        // SAFETY: HookStore's caller proves index is in the initialized IndexedMeta prefix.
        &unsafe { self.metadata.add(index.raw() as usize).as_ref() }.hook
    }
}

impl<T, Tag, const MAX: u32, H: IndexedHook, const N: usize, C: crate::depot::raw::Count> Drop
    for IndexedBlock<T, Tag, MAX, H, N, C>
{
    fn drop(&mut self) {
        let capacity = self.capacity();
        if capacity == 0 && N == 0 {
            return;
        }
        let metadata = unsafe {
            slice::from_raw_parts(self.metadata.as_ptr(), self.state().initialized as usize)
        };
        let values = unsafe { self.values() };
        let count = metadata.len() as u32;
        for (index, meta) in links::Index::positions(0..count).zip(metadata) {
            if meta.hook.is_linked(index) {
                // SAFETY: non-vacancy marks an initialized live value; each
                // initialized index is visited exactly once during terminal drop.
                unsafe { values.add(index.get()).as_mut().assume_init_drop() };
            }
        }
        // SAFETY: this owner retains the capacity admitted by its allocation recipe.
        let plan = unsafe {
            crate::alloc::raw::Recipe::build(IndexedState::recipe::<T, MAX, H, N>(capacity))
        };
        unsafe { plan.deallocate(self.allocation.cast()) };
    }
}
