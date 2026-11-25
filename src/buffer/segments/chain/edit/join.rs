use std::{mem, num::NonZero};

use segments::{assembly, assembly::total};

use crate::{
    buffer,
    buffer::{
        segments,
        segments::{
            Chain, Key, Pool, Totals,
            chain::edit::{Cause, Multi},
            handles,
            handles::{Descriptor, Occupied},
        },
    },
    depot::{
        arena::linked::{fifo::ends, slots},
        capacity,
        raw::Proof,
    },
};

pub(in crate::buffer::segments::chain) enum Promotion<'a> {
    Reserved(slots::Reserve<Descriptor, &'a slots::Store<Descriptor>>),
    Occupied(slots::Live<Descriptor, &'a slots::Store<Descriptor>>),
}

impl<'a> Promotion<'a> {
    #[inline(always)]
    pub(in crate::buffer::segments::chain) fn try_reserve(
        store: &'a slots::Store<Descriptor>,
    ) -> Result<Self, capacity::Shortage> {
        slots::Reserve::try_new(store, capacity::Count::new(1)).map(Self::Reserved)
    }
}

impl Key {
    /// # Safety
    /// The key and prior describe the same unchanged target in this pool. The nonempty moved
    /// partition is disjoint; promotion owns a descriptor exactly when the combined key needs one.
    #[inline(always)]
    pub(in crate::buffer::segments::chain) unsafe fn append<T>(
        &mut self,
        handle: &impl segments::Handle<T>,
        prior: Option<Occupied>,
        promotion: Option<Promotion<'_>>,
        mut moved: ends::Exclusive<slots::Index>,
        totals: Totals,
    ) {
        let nodes = handles::nodes(handle);
        if let Some(Occupied::Multi(index)) = prior {
            let desc = unsafe { &mut *handles::descriptors(handle).value_ptr(index) };
            unsafe { desc.links.append_chain(nodes, moved) };
            desc.totals = totals;
        } else {
            if let Some(Occupied::Single(index)) = prior {
                // SAFETY: the moved run is already nonempty; its tail remains the outer tail.
                unsafe { moved.link_front(nodes, index) };
            }
            if let Some(promotion) = promotion {
                let desc = Descriptor {
                    links: moved,
                    totals,
                };
                let index = match promotion {
                    Promotion::Reserved(mut reserve) => {
                        // SAFETY: promotion owns exactly one unused descriptor credit.
                        unsafe {
                            slots::Reserve::claim(Proof::new(&mut reserve), desc).into_index()
                        }
                    }
                    Promotion::Occupied(slot) => {
                        // SAFETY: the donated initialized slot owns no remaining source nodes.
                        let (store, index) = unsafe { slot.into_raw_parts() };
                        unsafe { *store.value_ptr(index) = desc };
                        index
                    }
                };
                *self = Key::multi(index);
            } else {
                *self = Key::single(moved.head_raw());
            }
        }
    }
}

impl<'a, T, K: From<Occupied>> From<Multi<'a, T, Pool<T>>> for (K, &'a mut Chain<T>) {
    fn from(edit: Multi<'a, T, Pool<T>>) -> Self {
        (Occupied::Multi(edit.index).into(), edit.sequence)
    }
}

pub(in crate::buffer::segments) enum Rejected {
    Total(total::Error),
    Capacity(segments::Count, Totals, Cause),
}

pub(in crate::buffer::segments::chain) enum Joined {
    Target,
    Source,
}

impl<T: buffer::raw::Segment> Chain<T> {
    /// Joins two chains from this exact pool without touching payload owners.
    pub fn try_append(&mut self, source: &mut Self) -> Result<(), segments::Error> {
        if !self.is_same(source) {
            return Err(segments::Error::DifferentPool);
        }
        if let Some(from) = source.key.state() {
            // SAFETY: these disjoint chains own the decoded keys in the same pool.
            unsafe { Self::join::<true, false>((self.key.state(), self), (from, source)) }?;
        }
        Ok(())
    }

    /// Moves every incoming owner into this pool, preserving the source on rejection.
    pub fn try_extend(
        &mut self,
        mut source: segments::Many<T>,
    ) -> Result<(), crate::mem::Rejected<segments::Many<T>, segments::Error>> {
        let same = self.is_same(source.as_chain());
        // SAFETY: the exclusive Many edit retains its descriptor and both pools are unchanged.
        match unsafe { Self::join_from::<false>(same, (self.key.state(), self), source.edit()) } {
            // SAFETY: the fixed target accepted the source's complete partition.
            Ok(_) => {
                unsafe { source.0.release_empty() };
                Ok(())
            }
            Err(error) => Err(crate::mem::Rejected::new(source, error.into())),
        }
    }

    /// # Safety
    /// Both keys belong to their exclusive chains and `same` is their pool identity.
    /// EITHER permits the target to take the source's pool when both are consumed.
    pub(in crate::buffer::segments::chain) unsafe fn join_from<'a, const EITHER: bool>(
        same: bool,
        target: impl Into<(Option<Occupied>, &'a mut Self)>,
        source: impl Into<(Occupied, &'a mut Self)>,
    ) -> Result<Joined, Rejected>
    where
        T: 'a,
    {
        if same {
            unsafe { Self::join::<true, false>(target, source) }
        } else {
            unsafe { Self::join::<false, EITHER>(target, source) }
        }
    }

    /// # Safety
    /// Each owner retains its supplied key. SAME is their pool identity. Only a
    /// consuming join may select EITHER pool for the result.
    unsafe fn join<'a, const SAME: bool, const EITHER: bool>(
        target: impl Into<(Option<Occupied>, &'a mut Self)>,
        source: impl Into<(Occupied, &'a mut Self)>,
    ) -> Result<Joined, Rejected>
    where
        T: 'a,
    {
        let (prior, target) = target.into();
        let (from, source) = source.into();
        if SAME && prior.is_none() {
            mem::swap(&mut target.key, &mut source.key);
            return Ok(Joined::Target);
        }
        let (current, len, resident) = unsafe { target.totals_at(prior.as_ref()) };
        let (added, bytes, retained) = unsafe { source.totals_at(Some(&from)) };
        let count = if SAME {
            current.into_raw().wrapping_add(added.into_raw())
        } else {
            total::Error::count(current, added)
                .map_err(Rejected::Total)?
                .into_raw()
        };
        let len = total::Error::logical(len, bytes).map_err(Rejected::Total)?;
        let resident = total::Error::resident(resident, retained).map_err(Rejected::Total)?;
        // SAFETY: the source is nonempty. Same-store partitions are disjoint and fit
        // physical node capacity, so their sum cannot wrap; cross-store sums are checked.
        let sum = Totals {
            count: unsafe { NonZero::new_unchecked(count) },
            len,
            resident,
        };
        let nodes = handles::nodes(&target.handle);
        let descs = handles::descriptors(&target.handle);
        if SAME && let (Some(Occupied::Single(left)), Occupied::Multi(right)) = (&prior, &from) {
            // SAFETY: this descriptor stays in its original slot and gains the disjoint singleton.
            let desc = unsafe { &mut *descs.value_ptr(*right) };
            unsafe { desc.links.link_front(nodes, *left) };
            desc.totals = sum;
            target.key = mem::replace(&mut source.key, Key::EMPTY);
            return Ok(Joined::Target);
        }
        let needed = capacity::Count::new(added.into_raw());
        if !SAME {
            let reject = |shortage| Rejected::Capacity(current, sum, Cause::Nodes(shortage));
            if EITHER && let (Some(Occupied::Multi(left)), Occupied::Multi(right)) = (&prior, &from)
            {
                let source_nodes = handles::nodes(&source.handle);
                let prefix_count = capacity::Count::new(current.into_raw());
                let prefer_prefix = current < added;
                let prepend = if prefer_prefix && source_nodes.check(prefix_count).is_ok() {
                    true
                } else if let Err(shortage) = nodes.check(needed) {
                    if prefer_prefix || source_nodes.check(prefix_count).is_err() {
                        return Err(reject(shortage));
                    }
                    true
                } else {
                    false
                };
                if prepend {
                    // SAFETY: the destination admitted the prefix. Its descriptor keeps its own tail.
                    let reserve = unsafe { slots::Reserve::new(source_nodes, prefix_count) };
                    let prefix = unsafe { descs.take::<_, true>(*left) }.links;
                    let desc =
                        unsafe { &mut *handles::descriptors(&source.handle).value_ptr(*right) };
                    unsafe {
                        reserve.move_through::<true>(
                            nodes,
                            prefix.head_raw(),
                            prefix.tail_raw(),
                            &mut desc.links,
                        )
                    };
                    desc.totals = sum;
                    target.key = Key::EMPTY;
                    return Ok(Joined::Source);
                }
            } else {
                nodes.check(needed).map_err(reject)?;
            }
        }
        let promotion = if sum.count.get() > 1 && !matches!(prior, Some(Occupied::Multi(_))) {
            Some(Promotion::try_reserve(descs).map_err(|shortage| {
                Rejected::Capacity(current, sum, Cause::Descriptors(shortage))
            })?)
        } else {
            None
        };
        // All fallible admissions are complete. Debit the destination before recycling any source slot.
        let reserve = if SAME {
            None
        } else {
            Some(unsafe { slots::Reserve::new(nodes, needed) })
        };
        let input = match from {
            // SAFETY: the exclusive source owns this singleton or the descriptor's whole partition.
            Occupied::Single(index) => unsafe { ends::Exclusive::from_ends(index, index) },
            Occupied::Multi(index) => {
                unsafe { handles::descriptors(&source.handle).take::<_, true>(index) }.links
            }
        };
        let moved = match reserve {
            Some(reserve) => unsafe { reserve.move_from(handles::nodes(&source.handle), input) },
            None => input,
        };
        // SAFETY: the linked or moved partition and any promotion now belong to this target.
        unsafe {
            target
                .key
                .append(&target.handle, prior, promotion, moved, sum)
        };
        source.key = Key::EMPTY;
        Ok(Joined::Target)
    }
}

impl Rejected {
    #[inline(always)]
    pub(in crate::buffer::segments::chain) fn try_reserve<T: buffer::raw::Segment>(
        self,
    ) -> Result<segments::Exact<T, ()>, assembly::Error> {
        match self {
            Self::Total(error) => Err(assembly::Error::Total(error)),
            Self::Capacity(current, sum, cause) => {
                segments::Exact::try_reserve(current, sum).map_err(|error| cause.allocation(error))
            }
        }
    }
}

impl From<Rejected> for segments::Error {
    fn from(rejection: Rejected) -> Self {
        match rejection {
            Rejected::Total(cause) => cause.into(),
            Rejected::Capacity(_, _, cause) => cause.into_error(),
        }
    }
}
