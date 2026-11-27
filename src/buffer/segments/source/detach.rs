use std::{mem, num::NonZero, ptr};

use super::{ContiguousPool, CopyError, Copies, Scoped, Sequence, SequenceState, chain::{Descriptor, Totals}, pool::Partition};
use crate::{
    alloc,
    buffer::{self, segments::{self, assembly, assembly::total, key::{Key, Occupied}}, storage, write::consume},
    depot::{arena::linked::{fifo::ends, slots}, capacity, raw::Proof},
};

pub struct Detach<'loan, 'app, 'd> {
    source: &'loan mut Scoped<'app, 'd>,
    output: Option<ContiguousPool<'static>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetachError {
    Copy(CopyError),
    Resident { segment: segments::Count, cause: assembly::Overflow },
}

impl<'app, 'd> Scoped<'app, 'd> {
    pub fn try_prepare_owned(&mut self, initial: usize) -> Result<usize, (segments::Count, total::Error)> {
        let result = 'prepared: {
            let mut bytes = initial;
            let root = self.root;
            let mut total = match self.key.state() {
                Some(Occupied::Multi(index)) => {
                    // SAFETY: this exclusive partition retains its original descriptor.
                    Some(unsafe { &mut *root.descriptors.value_ptr(index) })
                }
                _ => None,
            };
            let mut next = self.head();
            let mut ordinal = 0;
            while next.get().is_some() {
                let index = next;
                // SAFETY: this partition owns the original node and its successor.
                next = unsafe { root.nodes.next(index) };
                let owner = unsafe { &mut *root.nodes.value_ptr(index) };
                let before = buffer::Residency::resident(owner);
                match owner.prepare_owned() {
                    Some(scoped) => match total::Error::logical(bytes, scoped.len()) {
                        Ok(total) => bytes = total,
                        Err(error) => break 'prepared Err((segments::Count::new(ordinal), error)),
                    },
                    None => if let Some(descriptor) = &mut total {
                        match total::Error::resident(descriptor.totals.resident - before, buffer::Residency::resident(owner)) {
                            Ok(total) => descriptor.totals.resident = total,
                            Err(error) => break 'prepared Err((segments::Count::new(ordinal), error)),
                        }
                    },
                }
                ordinal += 1;
            }
            Ok(bytes)
        };
        if result.is_err() { self.clear(); }
        result
    }

    pub fn try_detach(&mut self) -> Result<Detach<'_, 'app, 'd>, (segments::Count, alloc::Error)> {
        let count = self.count();
        let output = if count.is_many() {
            Some(ContiguousPool::try_new(segments::Plan {
                segments: count.into_raw() as usize,
                chains: 1,
            }).map_err(|error| (count, error))?)
        } else { None };
        Ok(Detach { source: self, output })
    }
}

impl Detach<'_, '_, '_> {
    pub fn finish(self, copies: &mut Copies) -> Result<Sequence<'static>, DetachError> {
        let Self { source, output } = self;
        let Some(output) = output else {
            return match source.pop() {
                None => Ok(Sequence::EMPTY),
                Some(owner) => {
                    let owner = copies.try_retain_nonempty(owner).map_err(DetachError::Copy)?;
                    Ok(Sequence { state: SequenceState::Contiguous(owner.into()) })
                }
            };
        };
        let input = source.root;
        // SAFETY: this private target exists only for the unchanged original multi partition.
        let index = unsafe { source.key.multi_index() };
        source.key = Key::EMPTY;
        let descriptor = unsafe { input.descriptors.detached(index) };
        let original = descriptor.get().totals;
        let root = output.header();
        // SAFETY: this fresh target was allocated for exactly the frozen source count.
        let mut reserve = unsafe { slots::Reserve::new(&root.nodes, capacity::Count::new(original.nodes.get())) };
        let mut links = ends::Exclusive::empty();
        let mut resident = 0usize;
        // SAFETY: the source key transferred this complete original chain to its drain.
        let nodes = unsafe { slots::Drain::new(&input.nodes, descriptor.get().links.head_raw()) };
        for node in nodes {
            let (owner, vacant) = node.take();
            drop(vacant);
            let owner = copies.try_retain_nonempty(owner).map_err(DetachError::Copy)?;
            let added = buffer::Residency::resident(&owner);
            resident = match resident.checked_add(added) {
                Some(resident) => resident,
                None => return Err(DetachError::Resident {
                    segment: segments::Count::new(original.nodes.get() - reserve.remaining().raw()),
                    cause: assembly::Overflow { current: resident, added },
                }),
            };
            // SAFETY: every frozen source node emits exactly one length-preserving owner.
            let index = unsafe {
                slots::Reserve::claim(Proof::new(&mut reserve), owner.into()).into_index()
            };
            unsafe { links.append_end(&root.nodes, index) };
        }
        // Every original node consumed one reserved credit; no unused debit remains.
        mem::forget(reserve);
        drop(descriptor);
        let totals = Totals { nodes: original.nodes, logical: (), len: original.len, resident };
        // SAFETY: this private allocation admitted its sole descriptor before any byte allocation.
        let index = unsafe { slots::Vacant::insert_one(&root.descriptors, Descriptor { links, totals }).into_index() };
        // SAFETY: this same root and key now own the complete initialized output partition.
        let output = unsafe { Partition::from_parts(output, Key::multi(index)) };
        Ok(Sequence { state: SequenceState::Prepared(output) })
    }
}

impl Copies {
    pub fn flatten(&mut self, source: &mut Scoped<'_, '_>) -> Result<storage::Shared, CopyError> {
        let Some(len) = NonZero::new(source.len()) else { return Ok(storage::Shared::new()); };
        let place = ptr::addr_of_mut!(self.state);
        let Some(state) = &mut self.state else {
            return Err(self.partition(consume::Error::new(len, 0)));
        };
        let start = state.len();
        let mut spare = state.spare();
        let result = source.try_drain(&mut spare);
        spare.commit();
        if let Err(cause) = result { return Err(self.partition(cause)); }
        // SAFETY: the admitted drain initialized exactly this same state's start..head.
        unsafe { Self::finish(place, state, &mut self.remaining, start) }
    }
}
