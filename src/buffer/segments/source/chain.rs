use std::{mem, num::NonZero, ptr};

use super::{ContiguousPool, Part, Pool, Prepared, Sequence, SequenceState, Source, State, pool, ranges};

type Header<'d> = super::pool::Header<Part<'d>, NonZero<u32>>;
type ContiguousHeader<'d> = pool::Header<storage::NonEmpty<resident::Shared<'d>>>;
use crate::{
    buffer::{self, hold::{Charge, ranges::retain}, resident, storage, segments::{self, assembly, assembly::total, key::{Key, Occupied}}},
    depot::{arena::linked::{self, fifo::ends, slots}, capacity},
    mem::{Rejected, raw, rc},
};

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(super) struct Totals<L = ()> {
    pub(super) nodes: NonZero<u32>,
    pub(super) logical: L,
    pub(super) len: usize,
    pub(super) resident: usize,
}

impl Totals<NonZero<u32>> {
    pub(super) fn part(part: &Part<'_>) -> Self {
        Self {
            logical: part.count(),
            nodes: NonZero::<u32>::MIN,
            len: part.len(),
            resident: part.resident(),
        }
    }

    pub(super) fn try_join(self, added: Self) -> Result<Self, total::Error> {
        let logical = self.logical.checked_add(added.logical.get()).ok_or_else(|| {
            total::Error::Count(assembly::Overflow {
                current: segments::Count::new(self.logical.get()),
                added: segments::Count::new(added.logical.get()),
            })
        })?;
        let len = total::Error::logical(self.len, added.len)?;
        let resident = total::Error::resident(self.resident, added.resident)?;
        // SAFETY: each node owns at least one logical range. The checked logical
        // sum therefore bounds this positive physical sum without another check.
        let nodes = unsafe { NonZero::new_unchecked(self.nodes.get() + added.nodes.get()) };
        Ok(Self { nodes, logical, len, resident })
    }

    fn plain(self) -> Totals<()> {
        Totals { nodes: self.nodes, logical: (), len: self.len, resident: self.resident }
    }
}

impl From<Totals<()>> for Totals<NonZero<u32>> {
    fn from(totals: Totals<()>) -> Self {
        Self { nodes: totals.nodes, logical: totals.nodes, len: totals.len, resident: totals.resident }
    }
}

#[derive(Debug)]
pub(super) struct Descriptor<L = ()> {
    pub(super) links: ends::Exclusive<slots::Index>,
    pub(super) totals: Totals<L>,
}

impl<L> Descriptor<L> {
    /// # Safety
    /// next is this original partition's first remaining node, followed by a
    /// live tail. len and resident are the removed head's admitted totals.
    pub(super) unsafe fn remove_front(&mut self, next: slots::Index, len: usize, resident: usize) {
        self.totals.nodes = segments::Plural(self.totals.nodes).tail();
        self.totals.len -= len;
        self.totals.resident -= resident;
        self.links = unsafe { ends::Exclusive::from_ends(next, self.links.tail_raw()) };
    }
}

#[derive(Debug)]
pub(super) struct Chain<'d, const MANY: bool = true> {
    pub(super) handle: Pool<'d>,
    pub(super) index: slots::Index,
}

impl<'d, const MANY: bool> Chain<'d, MANY> {
    pub(super) fn try_clone(&self) -> Result<Self, retain::Error> {
        let totals = self.totals();
        let pool = Pool::try_new(segments::Plan {
            segments: totals.nodes.get() as usize,
            chains: usize::from(MANY),
        }).map_err(retain::Error::Metadata)?;
        let root = pool.header();
        let mut links = ends::Exclusive::empty();
        // SAFETY: the immutable source retains this entire live partition.
        for part in unsafe { self.parts_from(self.head()) } {
            let part = part.try_clone().map_err(retain::Error::Retain)?;
            // SAFETY: this private allocation admitted exactly the source's physical count.
            let index = unsafe { slots::Vacant::insert_one(&root.nodes, part).into_index() };
            unsafe { links.append_end(&root.nodes, index) };
        }
        let index = if MANY {
            // SAFETY: the private allocation also admitted its sole descriptor.
            unsafe { slots::Vacant::insert_one(&root.descriptors, Descriptor { links, totals }).into_index() }
        } else {
            links.head_raw()
        };
        Ok(Self { handle: pool, index })
    }

    pub(super) fn totals(&self) -> Totals<NonZero<u32>> {
        if MANY {
            // SAFETY: this phase retains its live descriptor in this exact pool.
            unsafe { self.handle.header().descriptors.value(self.index) }.totals
        } else {
            Totals::part(self.front())
        }
    }

    pub(super) fn head(&self) -> slots::Index {
        if MANY {
            // SAFETY: this phase retains its live descriptor.
            unsafe { self.handle.header().descriptors.value(self.index) }.links.head_raw()
        } else {
            self.index
        }
    }

    fn links(&self) -> ends::Exclusive<slots::Index> {
        if MANY {
            // SAFETY: only this chain owns these ends; the copy is consumed before its owner changes.
            unsafe { ptr::read(&self.handle.header().descriptors.value(self.index).links) }
        } else {
            // SAFETY: this phase owns exactly this one nonempty node.
            unsafe { ends::Exclusive::from_ends(self.index, self.index) }
        }
    }

    /// # Safety
    /// The index is a live suffix of this same immutably borrowed chain.
    pub(super) unsafe fn parts_from(&self, index: slots::Index) -> linked::Iter<'_, Part<'d>> {
        unsafe { linked::Iter::new(&self.handle.header().nodes, index) }
    }

    pub(super) fn front(&self) -> &Part<'d> {
        // SAFETY: either phase proves a nonempty live partition in its retained pool.
        unsafe { self.handle.header().nodes.value(self.head()) }
    }

    /// # Safety
    /// All destination node credits were admitted. KEEP transfers this exact pool
    /// edge to the final Source; descriptor names a reused slot only in this root.
    unsafe fn move_into<const KEEP: bool>(
        self,
        root: &Header<'d>,
        descriptor: Option<slots::Index>,
    ) -> ends::Exclusive<slots::Index> {
        let original = mem::ManuallyDrop::new(self);
        let input = original.handle.header();
        let links = original.links();
        let input_descriptor = if MANY { Some(original.index) } else { None };
        let output = unsafe {
            move_links(input, links, input_descriptor, root, descriptor)
        };
        if !KEEP {
            // SAFETY: the edge was not selected for the final Source.
            unsafe { drop(ptr::read(&original.handle)) };
        }
        output
    }
}

impl<'d> Chain<'d, false> {
    /// # Safety
    /// output is the Source state that exclusively owns this exact Node.
    pub(super) unsafe fn take_contiguous(&mut self, output: *mut State<'d>) -> Option<resident::Shared<'d>> {
        let root = self.handle.header();
        // SAFETY: the Node phase retains this initialized Part and its one return right.
        let Part::Contiguous(owner) = (unsafe { &mut *root.nodes.value_ptr(self.index) }) else {
            return None;
        };
        let owner = unsafe { ptr::read(owner) }.into_storage();
        let original = mem::ManuallyDrop::new(unsafe { ptr::read(self) });
        unsafe { ptr::write(output, State::Empty) };
        // SAFETY: the matched payload field was consumed once. This same-slot marker
        // transfers only the vacant metadata return right to its existing destructor.
        unsafe {
            root.nodes.set_next(original.index, original.index);
            drop(slots::Vacant::detached(&root.nodes, original.index));
            drop(ptr::read(&original.handle));
        }
        Some(owner)
    }
}

impl<'d> Prepared<'d> {
    pub fn try_take(&mut self, amount: usize) -> Result<Sequence<'d>, segments::Error> {
        let len = self.len();
        buffer::write::consume::Error::check(amount, len).map_err(segments::Error::Boundary)?;
        let Some(amount_nz) = NonZero::new(amount) else { return Ok(Sequence::EMPTY); };
        if amount != len {
            // SAFETY: this unchanged partition owns the admitted proper prefix.
            let (selected, []) = unsafe { select_prepared::<0>(self, amount_nz) };
            return unsafe { take_prepared(self, selected) };
        }
        // SAFETY: the admitted whole prefix is nonempty and retains this key.
        let state = match unsafe { self.key.occupied() } {
            Occupied::Single(index) => {
                let owner = unsafe { self.root().nodes.take::<_, true>(index) };
                self.key = Key::EMPTY;
                SequenceState::Contiguous(owner)
            }
            Occupied::Multi(_) => {
                let handle = self.root.try_clone().map_err(segments::Error::Retain)?;
                let key = mem::replace(&mut self.key, Key::EMPTY);
                SequenceState::Prepared(unsafe { Prepared::from_parts(handle, key) })
            }
        };
        Ok(Sequence { state })
    }

    pub fn try_consume(&mut self, amount: usize) -> Result<(), buffer::write::consume::Error> {
        let len = self.len();
        buffer::write::consume::Error::check(amount, len)?;
        let Some(amount_nz) = NonZero::new(amount) else { return Ok(()); };
        if amount == len {
            self.clear();
        } else {
            // SAFETY: the proper prefix remains in the same exclusively borrowed root.
            let (selected, []) = unsafe { select_prepared::<0>(self, amount_nz) };
            unsafe { discard_prepared(self, selected) };
        }
        Ok(())
    }

    pub fn try_append(&mut self, source: &mut Sequence<'d>) -> Result<(), segments::Error> {
        let Some(added) = source.totals() else { return Ok(()); };
        let totals = match self.totals() {
            Some(prior) => Totals::from(prior).try_join(added.into())?.plain(),
            None => added,
        };
        let pointer = ptr::from_ref(self.root());
        // SAFETY: the original target keeps this root through admission and publication.
        let root = unsafe { &*pointer };
        let same = match &source.state {
            SequenceState::Prepared(partition) => ptr::eq(partition.root(), root),
            _ => false,
        };
        root.nodes.check(capacity::Count::new(if same { 0 } else { added.nodes.get() }))
            .map_err(segments::Error::SegmentCapacity)?;
        let descriptor = match self.key.state() {
            Some(Occupied::Multi(index)) => Some(index),
            _ => match &source.state {
                SequenceState::Prepared(partition) if same => match partition.key.state() {
                    Some(Occupied::Multi(index)) => Some(index),
                    _ => None,
                },
                _ => None,
            },
        };
        if totals.nodes.get() > 1 && descriptor.is_none() {
            root.descriptors.check(capacity::Count::new(1))
                .map_err(segments::Error::ChainCapacity)?;
        }
        let mut links = match self.key.state() {
            None => ends::Exclusive::empty(),
            Some(Occupied::Single(index)) => unsafe { ends::Exclusive::from_ends(index, index) },
            Some(Occupied::Multi(index)) => unsafe { ptr::read(&root.descriptors.value(index).links) },
        };
        let incoming = match mem::replace(&mut source.state, SequenceState::Empty) {
            SequenceState::Empty => ends::Exclusive::empty(),
            SequenceState::Contiguous(owner) => {
                // SAFETY: exact destination node admission precedes source consumption.
                let index = unsafe { slots::Vacant::insert_one(&root.nodes, owner).into_index() };
                unsafe { ends::Exclusive::from_ends(index, index) }
            }
            SequenceState::Prepared(partition) => {
                let input = partition.root();
                let incoming = match partition.key.state() {
                    None => ends::Exclusive::empty(),
                    Some(Occupied::Single(index)) => unsafe {
                        move_links(input, ends::Exclusive::from_ends(index, index), None, root, descriptor)
                    },
                    Some(Occupied::Multi(index)) => unsafe {
                        move_links(input, ptr::read(&input.descriptors.value(index).links), Some(index), root, descriptor)
                    },
                };
                // SAFETY: every original node and descriptor transferred above.
                unsafe { partition.release_empty() };
                incoming
            }
        };
        if links.head_raw() == slots::Index::NONE { links = incoming; }
        else { unsafe { links.append_chain(&root.nodes, incoming) }; }
        // SAFETY: the unchanged target root owns all admitted, linked output nodes.
        self.key = unsafe { publish_key(root, links, totals, descriptor) };
        Ok(())
    }

    pub(super) fn try_clone(&self) -> Result<Self, retain::Error> {
        let Some(totals) = self.totals() else {
            return Ok(self.root.try_clone().map_err(retain::Error::Retain)?.into_partition());
        };
        let pool = ContiguousPool::try_new(segments::Plan {
            segments: totals.nodes.get() as usize,
            chains: usize::from(totals.nodes.get() > 1),
        }).map_err(retain::Error::Metadata)?;
        let root = pool.header();
        let mut links = ends::Exclusive::empty();
        // SAFETY: this unchanged partition retains the complete source sequence.
        for owner in unsafe { self.parts_from(self.head()) } {
            let owner = owner.try_clone().map_err(retain::Error::Retain)?;
            // SAFETY: the private destination admitted this exact physical count.
            let index = unsafe { slots::Vacant::insert_one(&root.nodes, owner).into_index() };
            unsafe { links.append_end(&root.nodes, index) };
        }
        // SAFETY: every node and the possible descriptor were admitted together.
        Ok(unsafe { publish_prepared(pool, links, totals, None) })
    }
}

impl<'d> Sequence<'d> {
    pub const EMPTY: Self = Self { state: SequenceState::Empty };

    pub fn len(&self) -> usize {
        match &self.state {
            SequenceState::Empty => 0,
            SequenceState::Contiguous(owner) => owner.len().get(),
            SequenceState::Prepared(partition) => partition.len(),
        }
    }

    pub fn is_empty(&self) -> bool { matches!(self.state, SequenceState::Empty) }

    pub fn count(&self) -> segments::Count {
        match &self.state {
            SequenceState::Empty => segments::Count::EMPTY,
            SequenceState::Contiguous(_) => segments::Count::ONE,
            SequenceState::Prepared(partition) => partition.count(),
        }
    }

    fn totals(&self) -> Option<Totals<()>> {
        match &self.state {
            SequenceState::Empty => None,
            SequenceState::Contiguous(owner) => Some(Totals {
                nodes: NonZero::<u32>::MIN, logical: (),
                len: owner.len().get(), resident: buffer::Residency::resident(owner),
            }),
            SequenceState::Prepared(partition) => partition.totals(),
        }
    }

    pub fn try_consume(&mut self, amount: usize) -> Result<(), buffer::write::consume::Error> {
        match &mut self.state {
            SequenceState::Empty => buffer::write::consume::Error::check(amount, 0),
            SequenceState::Contiguous(owner) => {
                let len = owner.len().get();
                buffer::write::consume::Error::check(amount, len)?;
                if amount == len {
                    self.state = SequenceState::Empty;
                } else if let Some(amount) = NonZero::new(amount) {
                    // SAFETY: this exclusive owner has an admitted strict prefix and nonempty suffix.
                    unsafe { owner.consume_prefix(amount) };
                }
                Ok(())
            }
            SequenceState::Prepared(partition) => {
                partition.try_consume(amount)?;
                match partition.key.state() {
                    None => self.state = SequenceState::Empty,
                    Some(Occupied::Single(index)) => {
                        // SAFETY: this detached sequence relinquishes its one remaining metadata node.
                        let owner = unsafe { partition.root().nodes.take::<_, true>(index) };
                        partition.key = Key::EMPTY;
                        self.state = SequenceState::Contiguous(owner);
                    }
                    Some(Occupied::Multi(_)) => {}
                }
                Ok(())
            }
        }
    }
}

enum Plain<'a, 'd> {
    Contiguous(&'a mut storage::NonEmpty<resident::Shared<'d>>, *mut State<'d>),
    Prepared(&'a mut Prepared<'d>, *mut State<'d>),
}

impl<'a, 'd> Plain<'a, 'd> {
    fn new(source: &'a mut Source<'d>) -> Option<Self> {
        let state = &raw mut source.state;
        match &mut source.state {
            State::Contiguous(owner) => Some(Self::Contiguous(owner, state)),
            State::Prepared(partition) => Some(Self::Prepared(partition, state)),
            _ => None,
        }
    }

    fn handle(&self) -> Option<&ContiguousPool<'d>> {
        match self {
            Self::Contiguous(..) => None,
            Self::Prepared(partition, _) => Some(&partition.root),
        }
    }

    fn descriptor(&self, same: bool) -> Option<slots::Index> {
        if same && let Self::Prepared(partition, _) = self
            && let Some(Occupied::Multi(index)) = partition.key.state()
        {
            return Some(index);
        }
        None
    }

    /// # Safety
    /// All destination credits were admitted; KEEP transfers this original root
    /// edge, otherwise this source relinquishes it after moving its partition.
    unsafe fn move_into<const KEEP: bool>(self, output: &ContiguousHeader<'d>, descriptor: Option<slots::Index>) -> ends::Exclusive<slots::Index> {
        match self {
            Self::Contiguous(owner, state) => {
                let owner = unsafe { ptr::read(owner) };
                let index = unsafe { slots::Vacant::insert_one(&output.nodes, owner).into_index() };
                unsafe { ptr::write(state, State::Empty) };
                unsafe { ends::Exclusive::from_ends(index, index) }
            }
            Self::Prepared(partition, state) => {
                let original = mem::ManuallyDrop::new(unsafe { ptr::read(partition) });
                let input = original.root();
                let (links, input_descriptor) = match original.key.state() {
                    None => (ends::Exclusive::empty(), None),
                    Some(Occupied::Single(index)) => (unsafe { ends::Exclusive::from_ends(index, index) }, None),
                    Some(Occupied::Multi(index)) => (unsafe { ptr::read(&input.descriptors.value(index).links) }, Some(index)),
                };
                let links = if links.head_raw() == slots::Index::NONE {
                    links
                } else {
                    unsafe { move_links(input, links, input_descriptor, output, descriptor) }
                };
                unsafe { ptr::write(state, State::Empty) };
                if !KEEP { unsafe { drop(ptr::read(&original.root)) }; }
                links
            }
        }
    }
}

fn admit_plain(root: &ContiguousHeader<'_>, left: &Plain<'_, '_>, right: &Plain<'_, '_>, counts: (NonZero<u32>, NonZero<u32>), totals: Totals<()>) -> Result<Option<slots::Index>, Space> {
    let left_same = left.handle().is_some_and(|handle| ptr::addr_eq(handle.header(), root));
    let right_same = right.handle().is_some_and(|handle| ptr::addr_eq(handle.header(), root));
    let nodes = if left_same { 0 } else { counts.0.get() }
        + if right_same { 0 } else { counts.1.get() };
    root.nodes.check(capacity::Count::new(nodes)).map_err(Space::Nodes)?;
    let descriptor = left.descriptor(left_same).or_else(|| right.descriptor(right_same));
    if totals.nodes.get() > 1 && descriptor.is_none() {
        root.descriptors.check(capacity::Count::new(1)).map_err(Space::Descriptors)?;
    }
    Ok(descriptor)
}

/// # Safety
/// Exact totals and metadata are admitted in root. LEFT/RIGHT select the sole
/// original edge transferred to handle; all other root edges are relinquished.
unsafe fn join_plain<'d, const LEFT: bool, const RIGHT: bool>(
    left: Plain<'_, 'd>, right: Plain<'_, 'd>, root: &ContiguousHeader<'d>,
    totals: Totals<()>, descriptor: Option<slots::Index>, handle: ContiguousPool<'d>,
) {
    let destination = match &left {
        Plain::Contiguous(_, destination) | Plain::Prepared(_, destination) => *destination,
    };
    let mut links = unsafe { left.move_into::<LEFT>(root, descriptor) };
    let incoming = unsafe { right.move_into::<RIGHT>(root, descriptor) };
    unsafe { links.append_chain(&root.nodes, incoming) };
    unsafe { ptr::write(destination, State::Prepared(publish_prepared(handle, links, totals, descriptor))) };
}

fn grow_plain<'d>(left: Plain<'_, 'd>, right: Plain<'_, 'd>, counts: (NonZero<u32>, NonZero<u32>), totals: Totals<()>) -> Result<(), assembly::Error> {
    let prefer_right = counts.0 < counts.1;
    let same = match (left.handle(), right.handle()) {
        (Some(left), Some(right)) => ptr::eq(left.header(), right.header()),
        _ => false,
    };
    let first = if prefer_right { right.handle() } else { left.handle() };
    let mut rejected = None;
    if let Some(handle) = first {
        let root = ptr::from_ref(handle.header());
        match admit_plain(unsafe { &*root }, &left, &right, counts, totals) {
            Ok(descriptor) => {
                let handle = unsafe { ptr::read(handle) };
                if prefer_right {
                    unsafe { join_plain::<false, true>(left, right, &*root, totals, descriptor, handle) };
                } else {
                    unsafe { join_plain::<true, false>(left, right, &*root, totals, descriptor, handle) };
                }
                return Ok(());
            }
            Err(error) => rejected = Some(error),
        }
    }
    if !same {
        let second = if prefer_right { left.handle() } else { right.handle() };
        if let Some(handle) = second {
            let root = ptr::from_ref(handle.header());
            match admit_plain(unsafe { &*root }, &left, &right, counts, totals) {
                Ok(descriptor) => {
                    let handle = unsafe { ptr::read(handle) };
                    if prefer_right {
                        unsafe { join_plain::<true, false>(left, right, &*root, totals, descriptor, handle) };
                    } else {
                        unsafe { join_plain::<false, true>(left, right, &*root, totals, descriptor, handle) };
                    }
                    return Ok(());
                }
                Err(error) => rejected = Some(error),
            }
        }
    }
    let handle = ContiguousPool::try_reserve(counts.0.get(), totals.nodes).map_err(|allocation| {
        match rejected {
            Some(Space::Nodes(shortage)) => assembly::Error::Nodes { shortage, allocation },
            Some(Space::Descriptors(shortage)) => assembly::Error::Descriptors { shortage, allocation },
            None => assembly::Error::Metadata(allocation),
        }
    })?;
    let root = ptr::from_ref(handle.header());
    unsafe { join_plain::<false, false>(left, right, &*root, totals, None, handle) };
    Ok(())
}

impl<'d> Chain<'d> {
    pub(super) fn try_extend(
        target: &mut Source<'d>,
        mut source: Source<'d>,
    ) -> Result<(), Rejected<Source<'d>, assembly::Error>> {
        let Some(added) = source.totals() else { return Ok(()); };
        let Some(prior) = target.totals() else {
            mem::swap(target, &mut source);
            return Ok(());
        };
        let totals = match prior.try_join(added) {
            Ok(totals) => totals,
            Err(error) => return Err(Rejected::new(source, assembly::Error::Total(error))),
        };
        if let (Some(left), Some(right)) = (Plain::new(target), Plain::new(&mut source)) {
            return match grow_plain(left, right, (prior.nodes, added.nodes), totals.plain()) {
                Ok(()) => Ok(()),
                Err(error) => Err(Rejected::new(source, error)),
            };
        }
        let same_root = match (root(target), root(&source)) {
            (Some(left), Some(right)) => ptr::eq(left, right),
            _ => false,
        };
        let prefer_source = prior.nodes < added.nodes;
        let first = if prefer_source {
            Self::try_existing::<true>(target, &mut source, totals)
        } else {
            Self::try_existing::<false>(target, &mut source, totals)
        };
        let mut rejected = match first {
            Some(Ok(())) => return Ok(()),
            Some(Err(error)) => Some(error),
            None => None,
        };
        if !same_root {
            let second = if prefer_source {
                Self::try_existing::<false>(target, &mut source, totals)
            } else {
                Self::try_existing::<true>(target, &mut source, totals)
            };
            match second {
                Some(Ok(())) => return Ok(()),
                Some(Err(error)) => rejected = Some(error),
                None => {}
            }
        }
        let pool = match Pool::try_reserve(prior.nodes.get(), totals.nodes) {
            Ok(pool) => pool,
            Err(allocation) => {
                let error = match rejected {
                    Some(Space::Nodes(shortage)) => assembly::Error::Nodes { shortage, allocation },
                    Some(Space::Descriptors(shortage)) => assembly::Error::Descriptors { shortage, allocation },
                    None => assembly::Error::Metadata(allocation),
                };
                return Err(Rejected::new(source, error));
            }
        };
        let pointer = ptr::from_ref(pool.header());
        // SAFETY: the fresh pool admitted both exact physical partitions and one descriptor.
        unsafe { Self::join_commit::<false, false>(&*pointer, target, &mut source, totals, None, pool) };
        Ok(())
    }

    pub(super) fn try_join(target: &mut Source<'d>, source: &mut Source<'d>) -> Result<(), segments::Error> {
        let Some(added) = source.totals() else { return Ok(()); };
        if target.is_empty() {
            mem::swap(target, source);
            return Ok(());
        }
        let prior = target.totals();
        if let (Some(left), Some(right)) = (Plain::new(target), Plain::new(source)) {
            let (Some(left_handle), Some(right_handle)) = (left.handle(), right.handle()) else {
                return Err(segments::Error::DifferentPool);
            };
            if !ptr::eq(left_handle.header(), right_handle.header()) {
                return Err(segments::Error::DifferentPool);
            }
            let totals = match prior {
                Some(prior) => prior.try_join(added)?.plain(),
                None => added.plain(),
            };
            let pointer = ptr::from_ref(left_handle.header());
            let counts = (prior.map_or(NonZero::<u32>::MIN, |prior| prior.nodes), added.nodes);
            let descriptor = admit_plain(unsafe { &*pointer }, &left, &right, counts, totals)
                .map_err(segments::Error::from)?;
            let handle = unsafe { ptr::read(left_handle) };
            unsafe { join_plain::<true, false>(left, right, &*pointer, totals, descriptor, handle) };
            return Ok(());
        }
        let (Some(left), Some(right)) = (root(target), root(source)) else {
            return Err(segments::Error::DifferentPool);
        };
        if !ptr::eq(left, right) { return Err(segments::Error::DifferentPool); }
        let pointer = ptr::from_ref(left);
        let totals = match prior {
            Some(prior) => prior.try_join(added)?,
            None => added,
        };
        // SAFETY: the unchanged Sources retain their identical physical root.
        unsafe { Self::join_at(&*pointer, target, source, totals) }
    }

    pub(super) fn append_in(pool: &Pool<'d>, target: &mut Source<'d>, source: &mut Source<'d>) -> Result<(), segments::Error> {
        let Some(added) = source.totals() else { return Ok(()); };
        let totals = match target.totals() {
            Some(prior) => prior.try_join(added)?,
            None => added,
        };
        unsafe { Self::join_at(pool.header(), target, source, totals) }
    }

    fn try_existing<const RIGHT: bool>(target: &mut Source<'d>, source: &mut Source<'d>, totals: Totals<NonZero<u32>>) -> Option<Result<(), Space>> {
        let selected = if RIGHT { &source.state } else { &target.state };
        let (pointer, edge) = match selected {
            State::Node(chain) => (ptr::from_ref(chain.handle.header()), ptr::from_ref(&chain.handle)),
            State::Mixed(chain) => (ptr::from_ref(chain.handle.header()), ptr::from_ref(&chain.handle)),
            _ => return None,
        };
        // SAFETY: the selected original Source holds this same edge until commit.
        let root = unsafe { &*pointer };
        let descriptor = match admit(root, target, source, totals) {
            Ok(descriptor) => descriptor,
            Err(error) => return Some(Err(error)),
        };
        let handle = unsafe { ptr::read(edge) };
        if RIGHT {
            unsafe { Self::join_commit::<false, true>(root, target, source, totals, descriptor, handle) };
        } else {
            unsafe { Self::join_commit::<true, false>(root, target, source, totals, descriptor, handle) };
        }
        Some(Ok(()))
    }

    /// # Safety
    /// A supplied root is retained by the external Pool or one of these unchanged Sources.
    unsafe fn join_at(root: &Header<'d>, target: &mut Source<'d>, source: &mut Source<'d>, totals: Totals<NonZero<u32>>) -> Result<(), segments::Error> {
        let left = same(target, root);
        let right = same(source, root);
        if target.is_empty() && right {
            mem::swap(target, source);
            return Ok(());
        }
        let descriptor = admit(root, target, source, totals).map_err(segments::Error::from)?;
        match &target.state {
            State::Node(chain) if left => {
                let handle = unsafe { ptr::read(&chain.handle) };
                unsafe { Self::join_commit::<true, false>(root, target, source, totals, descriptor, handle) };
            }
            State::Mixed(chain) if left => {
                let handle = unsafe { ptr::read(&chain.handle) };
                unsafe { Self::join_commit::<true, false>(root, target, source, totals, descriptor, handle) };
            }
            _ => match &source.state {
                State::Node(chain) if right => {
                    let handle = unsafe { ptr::read(&chain.handle) };
                    unsafe { Self::join_commit::<false, true>(root, target, source, totals, descriptor, handle) };
                }
                State::Mixed(chain) if right => {
                    let handle = unsafe { ptr::read(&chain.handle) };
                    unsafe { Self::join_commit::<false, true>(root, target, source, totals, descriptor, handle) };
                }
                _ => {
                    let handle = Pool::try_hold(root).map_err(segments::Error::Retain)?;
                    unsafe { Self::join_commit::<false, false>(root, target, source, totals, descriptor, handle) };
                }
            },
        }
        Ok(())
    }

    /// # Safety
    /// Exact total/node/descriptor admission is complete. The selected edge is moved
    /// from LEFT or RIGHT, or is already independent, and both partitions are exclusive.
    unsafe fn join_commit<const LEFT: bool, const RIGHT: bool>(
        root: &Header<'d>, target: &mut Source<'d>, source: &mut Source<'d>,
        totals: Totals<NonZero<u32>>, descriptor: Option<slots::Index>, handle: Pool<'d>,
    ) {
        let mut links = unsafe { move_state::<LEFT>(&mut target.state, root, descriptor) };
        let incoming = unsafe { move_state::<RIGHT>(&mut source.state, root, descriptor) };
        if links.head_raw() == slots::Index::NONE {
            links = incoming;
        } else {
            unsafe { links.append_chain(&root.nodes, incoming) };
        }
        target.state = unsafe { publish(handle, links, totals, descriptor) };
    }

    pub(super) fn pop_part<const KEEP: bool>(source: &mut Source<'d>) -> Option<Part<'d>> {
        let output = &raw mut source.state;
        match &mut source.state {
            State::Empty => None,
            State::Contiguous(owner) => {
                let owner = unsafe { ptr::read(owner) };
                unsafe { ptr::write(output, State::Empty) };
                Some(Part::Contiguous(owner))
            }
            State::Ranges(owner) => {
                let owner = unsafe { ptr::read(owner) };
                unsafe { ptr::write(output, State::Empty) };
                Some(Part::Ranges(owner))
            }
            State::Prepared(partition) => {
                let part = partition.pop().map(Part::Contiguous);
                if partition.is_empty() {
                    source.state = State::Empty;
                } else if !KEEP {
                    inline_node(source);
                }
                part
            }
            State::Node(chain) => {
                let head = chain.index;
                let part = unsafe { ptr::read(chain.handle.header().nodes.value_ptr(head)) };
                unsafe { unlink_chain::<false, KEEP, 0>(chain, output, head, []) };
                Some(part)
            }
            State::Mixed(chain) => {
                let head = chain.head();
                let part = unsafe { ptr::read(chain.handle.header().nodes.value_ptr(head)) };
                unsafe { unlink_chain::<true, KEEP, 0>(chain, output, head, []) };
                Some(part)
            }
        }
    }

    pub(super) fn try_take<const KEEP: bool>(source: &mut Source<'d>, amount: usize) -> Result<Source<'d>, segments::Error> {
        Prefix::<0>::new(source, amount).map_err(segments::Error::Boundary)?.try_commit::<KEEP>()
    }
}

/// # Safety
/// len is this unchanged Source's first-span length, or zero if empty.
/// Every destination's component sums fit the original outstanding admission.
pub unsafe fn pop_front<const KEEP: bool, const N: usize>(
    source: &mut Source<'_>, len: usize, targets: [&mut Charge; N],
) -> usize {
    let output = &raw mut source.state;
    let resident = match &mut source.state {
        State::Empty => return 0,
        State::Contiguous(owner) => {
            let resident = buffer::Residency::resident(owner);
            source.state = State::Empty;
            resident
        }
        State::Ranges(owner) => {
            if owner.pop_front() {
                if N != 0 && owner.resident() != 0 {
                    for target in targets { super::hold::add(target, len, 0, 0); }
                }
                return 0;
            }
            let resident = owner.resident();
            source.state = State::Empty;
            resident
        }
        State::Prepared(partition) => {
            let root = partition.root.header();
            // SAFETY: Source retains this exact nonempty partition.
            match unsafe { partition.key.occupied() } {
                Occupied::Single(head) => {
                    let stored = unsafe { root.nodes.value(head) };
                    let resident = buffer::Residency::resident(stored);
                    let _owner = unsafe { ptr::read(stored.get_ref().owner()) };
                    drop(unsafe { slots::Vacant::detached(&root.nodes, head) });
                    let _root = unsafe { ptr::read(&partition.root) };
                    unsafe { ptr::write(output, State::Empty) };
                    resident
                }
                Occupied::Multi(index) => {
                    let descriptor = unsafe { &mut *root.descriptors.value_ptr(index) };
                    let head = descriptor.links.head_raw();
                    let stored = unsafe { root.nodes.value(head) };
                    let resident = buffer::Residency::resident(stored);
                    let _owner = unsafe { ptr::read(stored.get_ref().owner()) };
                    if descriptor.totals.nodes.get() == 2 {
                        let tail = descriptor.links.tail_raw();
                        if KEEP { partition.key = Key::single(tail); }
                        drop(unsafe { root.descriptors.detached(index) });
                        drop(unsafe { slots::Vacant::detached(&root.nodes, head) });
                        if !KEEP {
                            unsafe { inline_prepared(partition, output, tail) };
                        }
                    } else {
                        unsafe { descriptor.remove_front(root.nodes.next(head), len, resident) };
                        drop(unsafe { slots::Vacant::detached(&root.nodes, head) });
                    }
                    resident
                }
            }
        }
        State::Node(chain) => return unsafe {
            pop_linked::<false, KEEP, N>(chain, output, len, targets)
        },
        State::Mixed(chain) => return unsafe {
            pop_linked::<true, KEEP, N>(chain, output, len, targets)
        },
    };
    if N != 0 && resident != 0 {
        for target in targets { super::hold::add(target, len, resident, 1); }
    }
    resident
}

/// # Safety
/// chain and output name this Source's same live state; len is its first span.
unsafe fn pop_linked<'d, const MANY: bool, const KEEP: bool, const N: usize>(
    chain: *mut Chain<'d, MANY>, output: *mut State<'d>, len: usize,
    targets: [&mut Charge; N],
) -> usize {
    let head = unsafe { (*chain).head() };
    let root = unsafe { (*chain).handle.header() };
    let part = unsafe { &mut *root.nodes.value_ptr(head) };
    let resident = match part {
        Part::Contiguous(owner) => {
            let resident = buffer::Residency::resident(owner);
            let _owner = unsafe { ptr::read(owner.get_ref().owner()) };
            if MANY {
                unsafe { unlink_chain::<MANY, KEEP, 1>(chain, output, head, [(len, resident)]) };
            } else {
                unsafe { unlink_chain::<MANY, KEEP, 0>(chain, output, head, []) };
            }
            resident
        }
        Part::Ranges(owner) => {
            if owner.pop_front() {
                let resident = if N == 0 { 0 } else { owner.resident() };
                if MANY {
                    let descriptor = unsafe { &mut *root.descriptors.value_ptr((*chain).index) };
                    descriptor.totals.logical = unsafe { NonZero::new_unchecked(descriptor.totals.logical.get() - 1) };
                    descriptor.totals.len -= len;
                } else if !KEEP {
                    unsafe { inline_chain(chain, output, head) };
                }
                if resident != 0 {
                    for target in targets { super::hold::add(target, len, 0, 0); }
                }
                return 0;
            }
            let resident = owner.resident();
            let _owner = unsafe { ptr::read(&owner.owner) };
            if MANY {
                unsafe { unlink_chain::<MANY, KEEP, 1>(chain, output, head, [(len, resident)]) };
            } else {
                unsafe { unlink_chain::<MANY, KEEP, 0>(chain, output, head, []) };
            }
            resident
        }
    };
    if N != 0 && resident != 0 {
        for target in targets { super::hold::add(target, len, resident, 1); }
    }
    resident
}

/// # Safety
/// This original head has transferred its destruction authority. Its coordinate
/// bytes remain unchanged under that moved owner until this call recycles it.
/// R is zero for value return or one for the last logical span's exact totals.
unsafe fn unlink_chain<'d, const MANY: bool, const KEEP: bool, const R: usize>(
    chain: *mut Chain<'d, MANY>, output: *mut State<'d>, head: slots::Index,
    removed: [(usize, usize); R],
) {
    let root = unsafe { (*chain).handle.header() };
    if MANY {
        let descriptor = unsafe { &mut *root.descriptors.value_ptr((*chain).index) };
        let after = unsafe { root.nodes.next(head) };
        if descriptor.totals.nodes.get() == 2 {
            drop(unsafe { slots::Vacant::detached(&root.nodes, head) });
            drop(unsafe { root.descriptors.detached((*chain).index) });
            if KEEP {
                let original = mem::ManuallyDrop::new(unsafe { ptr::read(chain) });
                let handle = unsafe { ptr::read(&original.handle) };
                unsafe { ptr::write(output, State::Node(Chain { handle, index: after })) };
            } else {
                unsafe { inline_chain(chain, output, after) };
            }
        } else {
            let (logical, len, resident) = if R == 0 {
                // The value-return caller keeps the moved owner alive. Only this
                // local coordinate loan is used, and ends before the slot returns.
                let part = unsafe { root.nodes.value(head) };
                (part.count().get(), part.len(), part.resident())
            } else {
                let (len, resident) = removed[0];
                (1, len, resident)
            };
            drop(unsafe { slots::Vacant::detached(&root.nodes, head) });
            descriptor.totals.logical = unsafe { NonZero::new_unchecked(descriptor.totals.logical.get() - logical) };
            unsafe { descriptor.remove_front(after, len, resident) };
        }
    } else {
        let original = mem::ManuallyDrop::new(unsafe { ptr::read(chain) });
        unsafe { ptr::write(output, State::Empty) };
        drop(unsafe { slots::Vacant::detached(&root.nodes, head) });
        unsafe { drop(ptr::read(&original.handle)) };
    }
}

/// # Safety
/// The original chain's descriptor, if any, was retired. head is its sole
/// remaining live node; output retains this exact chain's original storage.
unsafe fn inline_chain<'d, const MANY: bool>(
    chain: *mut Chain<'d, MANY>, output: *mut State<'d>, head: slots::Index,
) {
    let original = mem::ManuallyDrop::new(unsafe { ptr::read(chain) });
    let part = unsafe { original.handle.header().nodes.take::<_, true>(head) };
    unsafe {
        ptr::write(output, state(part));
        drop(ptr::read(&original.handle));
    }
}


fn root<'a, 'd>(source: &'a Source<'d>) -> Option<&'a Header<'d>> {
    match &source.state {
        State::Node(chain) => Some(chain.handle.header()),
        State::Mixed(chain) => Some(chain.handle.header()),
        _ => None,
    }
}

fn same(source: &Source<'_>, target: &Header<'_>) -> bool {
    root(source).is_some_and(|root| ptr::addr_eq(root, target))
}

fn needed(source: &Source<'_>, same: bool) -> u32 {
    if same { 0 } else { source.totals().map_or(0, |totals| totals.nodes.get()) }
}

fn descriptor(source: &Source<'_>, root: &Header<'_>) -> Option<slots::Index> {
    match &source.state {
        State::Mixed(chain) if ptr::addr_eq(chain.handle.header(), root) => Some(chain.index),
        _ => None,
    }
}

/// # Safety
/// Every inserted node is covered by the destination's unconsumed admission;
/// KEEP transfers the original edge to the final Source instead of dropping it.
unsafe fn move_state<'d, const KEEP: bool>(
    source: &mut State<'d>, root: &Header<'d>, descriptor: Option<slots::Index>,
) -> ends::Exclusive<slots::Index> {
    let links = match source {
        State::Empty => return ends::Exclusive::empty(),
        State::Contiguous(part) => {
            let part = Part::Contiguous(unsafe { ptr::read(part) });
            let index = unsafe { slots::Vacant::insert_one(&root.nodes, part).into_index() };
            unsafe { ends::Exclusive::from_ends(index, index) }
        }
        State::Ranges(part) => {
            let part = Part::Ranges(unsafe { ptr::read(part) });
            let index = unsafe { slots::Vacant::insert_one(&root.nodes, part).into_index() };
            unsafe { ends::Exclusive::from_ends(index, index) }
        }
        State::Prepared(partition) => {
            let original = mem::ManuallyDrop::new(unsafe { ptr::read(partition) });
            let input = original.root();
            let links = match original.key.state() {
                None => ends::Exclusive::empty(),
                Some(Occupied::Single(index)) => {
                    let links = unsafe { ends::Exclusive::from_ends(index, index) };
                    unsafe { move_links(input, links, None, root, descriptor) }
                }
                Some(Occupied::Multi(index)) => {
                    let links = unsafe { ptr::read(&input.descriptors.value(index).links) };
                    unsafe { move_links(input, links, Some(index), root, descriptor) }
                }
            };
            // A plain root is distinct from this destination Part root.
            unsafe { drop(ptr::read(&original.root)) };
            links
        }
        State::Node(chain) => unsafe { ptr::read(chain).move_into::<KEEP>(root, descriptor) },
        State::Mixed(chain) => unsafe { ptr::read(chain).move_into::<KEEP>(root, descriptor) },
    };
    unsafe { ptr::write(source, State::Empty) };
    links
}

/// # Safety
/// The retained pool owns these linked nodes and their exact positive totals.
/// A descriptor is either the nominated existing live slot or was admitted vacant.
unsafe fn publish<'d>(handle: Pool<'d>, links: ends::Exclusive<slots::Index>, totals: Totals<NonZero<u32>>, descriptor: Option<slots::Index>) -> State<'d> {
    if totals.nodes.get() == 1 {
        State::Node(Chain { handle, index: links.head_raw() })
    } else {
        let root = handle.header();
        let value = Descriptor { links, totals };
        let index = match descriptor {
            Some(index) => {
                unsafe { *root.descriptors.value_ptr(index) = value };
                index
            }
            None => unsafe { slots::Vacant::insert_one(&root.descriptors, value).into_index() },
        };
        State::Mixed(Chain { handle, index })
    }
}

/// # Safety
/// The original root owns these exact live nodes and any nominated descriptor.
unsafe fn publish_prepared<'d>(
    handle: ContiguousPool<'d>,
    links: ends::Exclusive<slots::Index>,
    totals: Totals<()>,
    descriptor: Option<slots::Index>,
) -> Prepared<'d> {
    let key = unsafe { publish_key(handle.header(), links, totals, descriptor) };
    unsafe { Prepared::from_parts(handle, key) }
}

/// # Safety
/// The root owns the linked nodes and exact totals. A nominated descriptor is
/// already live in this root; otherwise its vacant credit was admitted.
unsafe fn publish_key(
    root: &ContiguousHeader<'_>, links: ends::Exclusive<slots::Index>,
    totals: Totals<()>, descriptor: Option<slots::Index>,
) -> Key {
    if totals.nodes.get() == 1 {
        Key::single(links.head_raw())
    } else {
        let value = Descriptor { links, totals };
        let index = match descriptor {
            Some(index) => {
                unsafe { *root.descriptors.value_ptr(index) = value };
                index
            }
            None => unsafe { slots::Vacant::insert_one(&root.descriptors, value).into_index() },
        };
        Key::multi(index)
    }
}

enum Space {
    Nodes(capacity::Shortage),
    Descriptors(capacity::Shortage),
}

impl From<Space> for segments::Error {
    fn from(error: Space) -> Self {
        match error {
            Space::Nodes(shortage) => Self::SegmentCapacity(shortage),
            Space::Descriptors(shortage) => Self::ChainCapacity(shortage),
        }
    }
}

fn admit(root: &Header<'_>, target: &Source<'_>, source: &Source<'_>, totals: Totals<NonZero<u32>>) -> Result<Option<slots::Index>, Space> {
    let nodes = needed(target, same(target, root)) + needed(source, same(source, root));
    root.nodes.check(capacity::Count::new(nodes)).map_err(Space::Nodes)?;
    let descriptor = descriptor(target, root).or_else(|| descriptor(source, root));
    if totals.nodes.get() > 1 && descriptor.is_none() {
        root.descriptors.check(capacity::Count::new(1)).map_err(Space::Descriptors)?;
    }
    Ok(descriptor)
}

pub struct Prefix<'a, 'd, const N: usize = 1> {
    source: &'a mut Source<'d>,
    amount: usize,
    charge: [Charge; N],
    selected: Option<Selection<NonZero<u32>, Boundary<'d>>>,
}

struct Selection<L, B> {
    first: slots::Index,
    last: slots::Index,
    next: slots::Index,
    full_nodes: u32,
    prefix: Totals<L>,
    suffix: Totals<L>,
    boundary: Option<B>,
}

struct ContiguousBoundary<'d> {
    source: *mut storage::NonEmpty<resident::Shared<'d>>,
    amount: NonZero<usize>,
}

impl ContiguousBoundary<'_> {
    /// # Safety
    /// This is the original owner's unchanged strict prefix under its exclusive loan.
    unsafe fn discard(self) {
        unsafe { (&mut *self.source).consume_prefix(self.amount) };
    }
}

impl<'d> From<Selection<(), ContiguousBoundary<'d>>> for Selection<NonZero<u32>, Boundary<'d>> {
    fn from(selected: Selection<(), ContiguousBoundary<'d>>) -> Self {
        Self {
            first: selected.first, last: selected.last, next: selected.next,
            full_nodes: selected.full_nodes,
            prefix: selected.prefix.into(), suffix: selected.suffix.into(),
            boundary: selected.boundary.map(|boundary| Boundary::Contiguous {
                source: boundary.source, amount: boundary.amount,
            }),
        }
    }
}

impl<'d> Selection<NonZero<u32>, Boundary<'d>> {
    /// # Safety
    /// This selection belongs to this unchanged typed contiguous partition.
    unsafe fn into_prepared(self, partition: &Prepared<'d>) -> Selection<(), ContiguousBoundary<'d>> {
        Selection {
            first: self.first, last: self.last, next: self.next, full_nodes: self.full_nodes,
            prefix: self.prefix.plain(), suffix: self.suffix.plain(),
            boundary: self.boundary.map(|boundary| ContiguousBoundary {
                // SAFETY: the selected frontier is the same typed node in this root.
                source: unsafe { partition.root().nodes.value_ptr(self.next) },
                amount: boundary.amount(),
            }),
        }
    }
}

enum Boundary<'d> {
    Contiguous {
        source: *mut storage::NonEmpty<resident::Shared<'d>>,
        amount: NonZero<usize>,
    },
    Ranges {
        source: *mut ranges::Owned<'d>,
        end: u32,
        finish: u32,
        next: u32,
        start: u32,
        amount: NonZero<usize>,
    },
}

impl<'d> Boundary<'d> {
    fn amount(&self) -> NonZero<usize> {
        match self {
            Self::Contiguous { amount, .. } | Self::Ranges { amount, .. } => *amount,
        }
    }

    unsafe fn part(part: &mut Part<'d>, amount: NonZero<usize>) -> Self {
        match part {
            Part::Contiguous(source) => Self::Contiguous { source, amount },
            Part::Ranges(source) => unsafe { Self::ranges(source, amount) },
        }
    }

    unsafe fn ranges(source: &mut ranges::Owned<'d>, amount: NonZero<usize>) -> Self {
        let mut left = amount.get();
        let mut index = source.first;
        loop {
            let (start, end) = unsafe { source.span(index) };
            let len = (end - start) as usize;
            if left <= len {
                let finish = start + left as u32;
                let (next, start) = if left == len {
                    let next = index + 1;
                    (next, unsafe { source.span(next) }.0)
                } else {
                    (index, finish)
                };
                return Self::Ranges { source, end: index + 1, finish, next, start, amount };
            }
            left -= len;
            index += 1;
        }
    }

    fn count(&self) -> u32 {
        match self {
            Self::Contiguous { .. } => 1,
            // SAFETY: Prefix retains the original Source exclusively until this selection is consumed.
            Self::Ranges { source, end, .. } => end - unsafe { (**source).first },
        }
    }

    fn remaining(&self) -> u32 {
        match self {
            Self::Contiguous { .. } => 1,
            Self::Ranges { source, next, .. } => (unsafe { (**source).end }) - next,
        }
    }

    /// # Safety
    /// This boundary remains inside its Prefix's unchanged exclusive source.
    unsafe fn retain(&self) -> Result<Cut<'_, 'd>, rc::Error> {
        use buffer::raw::Retain as _;
        Ok(match *self {
            Self::Contiguous { source, amount } => {
                let source = unsafe { &mut *source };
                let edge = source.get_ref().owner().try_retain()?;
                Cut::Contiguous { source, edge, amount }
            }
            Self::Ranges { source, end, finish, next, start, amount } => {
                let source = unsafe { &mut *source };
                let edge = source.owner.try_clone()?;
                Cut::Ranges { source, edge, end, finish, next, start, amount }
            }
        })
    }

    /// # Safety
    /// The original Source remains exclusively borrowed and this proper prefix is discarded once.
    unsafe fn discard(self) {
        match self {
            Self::Contiguous { source, amount } => {
                let owner = unsafe { &mut *source };
                // SAFETY: a nonempty suffix remains in the original admitted owner.
                unsafe { owner.consume_prefix(amount) };
            }
            Self::Ranges { source, next, start, amount, .. } => {
                let owner = unsafe { &mut *source };
                owner.first = next;
                owner.start = start;
                owner.len -= amount.get();
            }
        }
    }
}

/// # Safety
/// amount is a nonempty proper prefix of this unchanged exclusive partition.
unsafe fn select_prepared<'d, const N: usize>(partition: &mut Prepared<'d>, amount: NonZero<usize>) -> (Selection<(), ContiguousBoundary<'d>>, [Charge; N]) {
    let mut charge = [Charge::default(); N];
    let root = partition.root();
    // SAFETY: the proper prefix proves this original key nonempty.
    let (before, first) = match unsafe { partition.key.occupied() } {
        Occupied::Single(index) => {
            let owner = unsafe { root.nodes.value(index) };
            (Totals { nodes: NonZero::<u32>::MIN, logical: (), len: owner.len().get(), resident: buffer::Residency::resident(owner) }, index)
        }
        Occupied::Multi(index) => {
            let descriptor = unsafe { root.descriptors.value(index) };
            (descriptor.totals, descriptor.links.head_raw())
        }
    };
    let mut next = first;
    let mut last = slots::Index::NONE;
    let mut full_nodes = 0u32;
    let mut full_resident = 0usize;
    let mut left = amount;
    let boundary = loop {
        // SAFETY: the admitted byte prefix stays in this same exclusive partition.
        let owner = unsafe { &mut *root.nodes.value_ptr(next) };
        let len = owner.len().get();
        let resident = buffer::Residency::resident(owner);
        if N == 1 && resident != 0 {
            for charge in &mut charge {
                charge.logical_bytes += left.get().min(len);
                charge.resident_bytes += resident;
                charge.owners += 1;
            }
        }
        if left.get() < len {
            break Some(ContiguousBoundary { source: owner, amount: left });
        }
        full_nodes += 1;
        full_resident += resident;
        last = next;
        next = unsafe { root.nodes.next(next) };
        match NonZero::new(left.get() - len) {
            Some(remaining) => left = remaining,
            None => break None,
        }
    };
    let prefix_resident = match &boundary {
        Some(_) => full_resident + buffer::Residency::resident(unsafe { root.nodes.value(next) }),
        None => full_resident,
    };
    // SAFETY: a proper nonempty prefix and suffix were selected above; every
    // plain node is exactly one logical span.
    let nodes = unsafe { NonZero::new_unchecked(full_nodes + u32::from(boundary.is_some())) };
    let remaining = unsafe { NonZero::new_unchecked(before.nodes.get() - full_nodes) };
    let prefix = Totals { nodes, logical: (), len: amount.get(), resident: prefix_resident };
    let suffix = Totals { nodes: remaining, logical: (), len: before.len - amount.get(), resident: before.resident - full_resident };
    (Selection { first, last, next, full_nodes, prefix, suffix, boundary }, charge)
}

impl<'a, 'd, const N: usize> Prefix<'a, 'd, N> {
    pub fn len(&self) -> usize { self.amount }

    pub fn charges(&self) -> [Charge; N] { self.charge }

    pub fn split_charges(&self) -> [Charge; N] {
        let mut charges = [Charge::default(); N];
        if N == 1 {
            let charge = match self.selected.as_ref().and_then(|selected| selected.boundary.as_ref()) {
                Some(Boundary::Contiguous { source, .. }) => Charge::from_split(buffer::Residency::resident(unsafe { &**source })),
                Some(Boundary::Ranges { source, .. }) => Charge::from_split(unsafe { (**source).resident() }),
                None => Charge::default(),
            };
            for output in &mut charges { *output = charge; }
        }
        charges
    }

    pub fn released_charges(&self) -> [Charge; N] {
        let mut charges = self.charge;
        for (charge, split) in charges.iter_mut().zip(self.split_charges()) {
            charge.resident_bytes -= split.resident_bytes;
            charge.owners -= split.owners;
        }
        charges
    }

}

impl<'a, 'd, const N: usize> Prefix<'a, 'd, N> {
    pub(super) fn new(source: &'a mut Source<'d>, amount: usize) -> Result<Self, buffer::write::consume::Error> {
        let len = source.len();
        buffer::write::consume::Error::check(amount, len)?;
        let Some(amount_nz) = NonZero::new(amount) else {
            return Ok(Self { source, amount, charge: [Charge::default(); N], selected: None });
        };
        if amount == len {
            let mut charge = [Charge::default(); N];
            if N == 1 {
                let total = Charge::from(&*source);
                for charge in &mut charge { *charge = total; }
            }
            return Ok(Self { source, amount, charge, selected: None });
        }
        let (selected, charge) = match &mut source.state {
            State::Empty => (None, [Charge::default(); N]),
            State::Contiguous(owner) => {
                let resident = buffer::Residency::resident(owner);
                let mut charge = [Charge::default(); N];
                if N == 1 {
                    for item in &mut charge { *item = Charge::from_owner(amount, resident); }
                }
                let suffix = Totals { logical: NonZero::<u32>::MIN, nodes: NonZero::<u32>::MIN, len: owner.len().get() - amount, resident };
                let selected = Some(Selection {
                    first: slots::Index::NONE, last: slots::Index::NONE, next: slots::Index::NONE, full_nodes: 0,
                    prefix: Totals { len: amount, ..suffix }, suffix,
                    boundary: Some(Boundary::Contiguous { source: owner, amount: amount_nz }),
                });
                (selected, charge)
            }
            State::Ranges(owner) => {
                let resident = owner.resident();
                let mut charge = [Charge::default(); N];
                if N == 1 {
                    for item in &mut charge { *item = Charge::from_owner(amount, resident); }
                }
                let boundary = unsafe { Boundary::ranges(owner, amount_nz) };
                let selected = Some(Selection {
                        first: slots::Index::NONE, last: slots::Index::NONE, next: slots::Index::NONE, full_nodes: 0,
                        prefix: Totals {
                            logical: unsafe { NonZero::new_unchecked(boundary.count()) },
                            nodes: NonZero::<u32>::MIN, len: amount, resident,
                        },
                        suffix: Totals {
                            logical: unsafe { NonZero::new_unchecked(boundary.remaining()) },
                            nodes: NonZero::<u32>::MIN, len: owner.len() - amount, resident,
                        },
                        boundary: Some(boundary),
                });
                (selected, charge)
            }
            State::Prepared(partition) => {
                let (selected, charge) = unsafe { select_prepared::<N>(partition, amount_nz) };
                (Some(selected.into()), charge)
            }
            State::Node(chain) => unsafe { Self::select::<false>(chain, amount_nz) },
            State::Mixed(chain) => unsafe { Self::select::<true>(chain, amount_nz) },
        };
        Ok(Self { source, amount, selected, charge })
    }

    unsafe fn select<const MANY: bool>(chain: &mut Chain<'d, MANY>, amount: NonZero<usize>) -> (Option<Selection<NonZero<u32>, Boundary<'d>>>, [Charge; N]) {
        let root = chain.handle.header();
        let before = chain.totals();
        let first = chain.head();
        let mut next = first;
        let mut last = slots::Index::NONE;
        let mut full_nodes = 0u32;
        let mut full_count = 0u32;
        let mut full_resident = 0usize;
        let mut charge = [Charge::default(); N];
        let mut left = amount;
        let boundary = loop {
            // SAFETY: the byte prefix and this live partition were admitted together.
            let part = unsafe { &mut *root.nodes.value_ptr(next) };
            let totals = Totals::part(part);
            if N == 1 && totals.resident != 0 {
                for charge in &mut charge {
                    charge.logical_bytes += left.get().min(totals.len);
                    charge.resident_bytes += totals.resident;
                    charge.owners += 1;
                }
            }
            if left.get() < totals.len {
                break Some(unsafe { Boundary::part(part, left) });
            }
            full_nodes += 1;
            full_count += totals.logical.get();
            full_resident += totals.resident;
            last = next;
            next = unsafe { root.nodes.next(next) };
            match NonZero::new(left.get() - totals.len) {
                Some(remaining) => left = remaining,
                None => break None,
            }
        };
        let (count, resident, remaining) = match &boundary {
            Some(boundary) => {
                let part = unsafe { root.nodes.value(next) };
                (full_count + boundary.count(), full_resident + part.resident(), before.logical.get() - full_count - part.count().get() + boundary.remaining())
            }
            None => (full_count, full_resident, before.logical.get() - full_count),
        };
        let prefix = Totals {
            logical: unsafe { NonZero::new_unchecked(count) },
            nodes: unsafe { NonZero::new_unchecked(full_nodes + u32::from(boundary.is_some())) },
            len: amount.get(), resident,
        };
        let suffix = Totals {
            logical: unsafe { NonZero::new_unchecked(remaining) },
            nodes: unsafe { NonZero::new_unchecked(before.nodes.get() - full_nodes) },
            len: before.len - amount.get(), resident: before.resident - full_resident,
        };
        (Some(Selection { first, last, next, full_nodes, prefix, suffix, boundary }), charge)
    }

    pub fn resident(&self) -> usize {
        if self.amount == 0 { return 0; }
        match &self.selected {
            Some(selected) => selected.prefix.resident,
            None => self.source.totals().map_or(0, |totals| totals.resident),
        }
    }

    pub fn try_commit<const KEEP: bool>(self) -> Result<Source<'d>, segments::Error> {
        if self.amount == 0 { return Ok(Source::EMPTY); }
        let Some(selected) = self.selected else {
            let mut output = mem::replace(self.source, Source::EMPTY);
            inline_node(&mut output);
            return Ok(output);
        };
        let destination = &raw mut self.source.state;
        if let State::Prepared(partition) = &mut self.source.state {
            // SAFETY: destination is the exact Source retaining this exclusive partition.
            return unsafe { commit_prepared::<KEEP>(partition, destination, selected) };
        }
        let Some(pointer) = root(self.source).map(ptr::from_ref) else {
            return match selected.boundary {
                Some(boundary) => {
                    let part = unsafe { boundary.retain() }.map_err(segments::Error::Retain)?.commit();
                    Ok(Source { state: state(part) })
                }
                None => Ok(mem::replace(self.source, Source::EMPTY)),
            };
        };
        let root = unsafe { &*pointer };
        let cut = match &selected.boundary {
            Some(boundary) => Some(unsafe { boundary.retain() }.map_err(segments::Error::Retain)?),
            None => None,
        };
        if selected.prefix.nodes.get() == 1 {
            let part = match cut {
                Some(cut) => cut.commit(),
                None => unsafe { root.nodes.take::<_, true>(selected.first) },
            };
            // The selected owner now lives outside metadata. The suffix's original
            // pool edge remains live until its last required slot operation finishes.
            drop(unsafe { suffix::<KEEP>(self.source, selected.next, selected.suffix, root, None) });
            return Ok(Source { state: state(part) });
        }
        if !KEEP && selected.suffix.nodes.get() == 1
            && let State::Mixed(chain) = &mut self.source.state
        {
            let split = cut.map(Cut::commit);
            let original = mem::ManuallyDrop::new(unsafe { ptr::read(chain) });
            unsafe { ptr::write(&mut self.source.state, State::Empty) };
            let (remaining, vacant) = unsafe { root.nodes.detached(selected.next) }.take();
            self.source.state = state(remaining);
            let split = match split {
                Some(part) => unsafe { vacant.insert(part).into_index() },
                None => { drop(vacant); slots::Index::NONE }
            };
            // A multi-part prefix leaves at least one whole original node before
            // its possible cut, and the donated last slot is already initialized.
            unsafe { root.nodes.set_next(selected.last, split) };
            let tail = if split == slots::Index::NONE { selected.last } else { split };
            let links = unsafe { ends::Exclusive::from_ends(selected.first, tail) };
            unsafe { *root.descriptors.value_ptr(original.index) = Descriptor { links, totals: selected.prefix } };
            let handle = unsafe { ptr::read(&original.handle) };
            return Ok(Source { state: State::Mixed(Chain { handle, index: original.index }) });
        }
        let handle = Pool::try_hold(root).map_err(segments::Error::Retain)?;
        root.nodes.check(capacity::Count::new(u32::from(cut.is_some()))).map_err(segments::Error::SegmentCapacity)?;
        let donor = if selected.suffix.nodes.get() == 1 { descriptor(self.source, root) } else { None };
        if donor.is_none() {
            root.descriptors.check(capacity::Count::new(1)).map_err(segments::Error::ChainCapacity)?;
        }
        let split = cut.map(Cut::commit);
        let links = unsafe { take_selected::<KEEP>(self.source, root, &selected, split, donor) };
        Ok(Source { state: unsafe { publish(handle, links, selected.prefix, donor) } })
    }

    pub(super) fn move_to(self, pool: &Pool<'d>, target: &mut Source<'d>) -> Result<(), segments::Error> {
        if self.amount == 0 { return Ok(()); }
        let Some(selected) = self.selected else { return Chain::append_in(pool, target, self.source); };
        let output = pool.header();
        let target_same = same(target, output);
        let input_same = same(self.source, output);
        let cut = match &selected.boundary {
            Some(boundary) => Some(unsafe { boundary.retain() }.map_err(segments::Error::Retain)?),
            None => None,
        };
        let totals = match target.totals() {
            Some(prior) => prior.try_join(selected.prefix)?,
            None => selected.prefix,
        };
        let nodes = needed(target, target_same) + if input_same { u32::from(cut.is_some()) } else { selected.prefix.nodes.get() };
        output.nodes.check(capacity::Count::new(nodes)).map_err(segments::Error::SegmentCapacity)?;
        let donor = if totals.nodes.get() > 1 {
            descriptor(target, output).or_else(|| {
                if input_same && selected.suffix.nodes.get() == 1 { descriptor(self.source, output) } else { None }
            })
        } else { None };
        if totals.nodes.get() > 1 && donor.is_none() {
            output.descriptors.check(capacity::Count::new(1)).map_err(segments::Error::ChainCapacity)?;
        }
        match &target.state {
            State::Node(chain) if target_same => {
                let handle = unsafe { ptr::read(&chain.handle) };
                let split = cut.map(Cut::commit);
                unsafe { Self::move_commit::<true>(self.source, target, output, &selected, split, totals, donor, handle) };
            }
            State::Mixed(chain) if target_same => {
                let handle = unsafe { ptr::read(&chain.handle) };
                let split = cut.map(Cut::commit);
                unsafe { Self::move_commit::<true>(self.source, target, output, &selected, split, totals, donor, handle) };
            }
            _ => {
                let handle = pool.try_clone().map_err(segments::Error::Retain)?;
                let split = cut.map(Cut::commit);
                unsafe { Self::move_commit::<false>(self.source, target, output, &selected, split, totals, donor, handle) };
            }
        }
        Ok(())
    }

    /// # Safety
    /// Both partitions and all output credits were admitted. KEEP moves the target's
    /// original pool edge; otherwise handle is the already-retained destination edge.
    unsafe fn move_commit<const KEEP: bool>(
        source: &mut Source<'d>, target: &mut Source<'d>, output: &Header<'d>, selected: &Selection<NonZero<u32>, Boundary<'d>>,
        split: Option<Part<'d>>, totals: Totals<NonZero<u32>>, donor: Option<slots::Index>, handle: Pool<'d>,
    ) {
        let moved = unsafe { take_selected::<true>(source, output, selected, split, donor) };
        let mut prior = unsafe { move_state::<KEEP>(&mut target.state, output, donor) };
        if prior.head_raw() == slots::Index::NONE { prior = moved; }
        else { unsafe { prior.append_chain(&output.nodes, moved) }; }
        target.state = unsafe { publish(handle, prior, totals, donor) };
    }

    pub fn discard<const KEEP: bool>(self) {
        if self.amount == 0 { return; }
        let Some(selected) = self.selected else {
            self.source.state = State::Empty;
            return;
        };
        let destination = &raw mut self.source.state;
        if let State::Prepared(partition) = &mut self.source.state {
            if KEEP || selected.suffix.nodes.get() > 1 {
                let selected = unsafe { selected.into_prepared(partition) };
                unsafe { discard_prepared(partition, selected) };
                return;
            }
            let pointer = ptr::from_ref(partition.root());
            if let Some(boundary) = selected.boundary {
                unsafe { boundary.discard() };
            }
            let root = unsafe { &*pointer };
            let edge = unsafe {
                prepared_suffix::<KEEP>(partition, destination, selected.next, selected.suffix.plain(), None)
            };
            if selected.full_nodes != 0 {
                unsafe { root.nodes.set_next(selected.last, slots::Index::NONE) };
                drop(unsafe { slots::Drain::new(&root.nodes, selected.first) });
            }
            drop(edge);
            return;
        }
        let pointer = root(self.source).map(ptr::from_ref);
        if let Some(boundary) = selected.boundary {
            // SAFETY: no retain, source mutation, or external call occurred after selection.
            unsafe { boundary.discard() };
        }
        if let Some(pointer) = pointer {
            let root = unsafe { &*pointer };
            let edge = unsafe { suffix::<KEEP>(self.source, selected.next, selected.suffix, root, None) };
            if selected.full_nodes != 0 {
                unsafe { root.nodes.set_next(selected.last, slots::Index::NONE) };
                drop(unsafe { slots::Drain::new(&root.nodes, selected.first) });
            }
            drop(edge);
        }
    }
}

impl<'a, 'd> Prefix<'a, 'd, 1> {
    pub fn charge(&self) -> Charge { let [charge] = self.charge; charge }

    pub fn split_charge(&self) -> Charge {
        let [charge] = self.split_charges();
        charge
    }

    pub fn released_charge(&self) -> Charge {
        let [charge] = self.released_charges();
        charge
    }
}

impl<'d, const N: usize> AsRef<Source<'d>> for Prefix<'_, 'd, N> {
    fn as_ref(&self) -> &Source<'d> { self.source }
}

/// # Safety
/// selected is this partition's unchanged proper prefix. The retained root
/// outlives both the suffix update and every retired prefix node.
unsafe fn discard_prepared<'d>(partition: &mut Prepared<'d>, selected: Selection<(), ContiguousBoundary<'d>>) {
    let pointer = ptr::from_ref(partition.root());
    if let Some(boundary) = selected.boundary {
        unsafe { boundary.discard() };
    }
    let root = unsafe { &*pointer };
    unsafe { set_prepared_suffix(partition, selected.next, selected.suffix, None) };
    if selected.full_nodes != 0 {
        unsafe { root.nodes.set_next(selected.last, slots::Index::NONE) };
        drop(unsafe { slots::Drain::new(&root.nodes, selected.first) });
    }
}

/// # Safety
/// destination is the Source state owning this partition; selected retains its
/// unchanged proper prefix. No other owner can mutate its payload or topology.
unsafe fn commit_prepared<'d, const KEEP: bool>(
    partition: &mut Prepared<'d>,
    destination: *mut State<'d>,
    selected: Selection<NonZero<u32>, Boundary<'d>>,
) -> Result<Source<'d>, segments::Error> {
    use buffer::raw::Retain as _;

    let selected = unsafe { selected.into_prepared(partition) };
    if KEEP || selected.suffix.nodes.get() > 1 {
        return unsafe { take_prepared(partition, selected) }.map(Source::from);
    }
    let pointer = ptr::from_ref(partition.root());
    let root = unsafe { &*pointer };
    let cut = match &selected.boundary {
        Some(boundary) => {
            // SAFETY: the original typed selection retains this exact frontier.
            let owner = unsafe { &mut *boundary.source };
            let edge = owner.get_ref().owner().try_retain().map_err(segments::Error::Retain)?;
            Some((owner, edge, boundary.amount))
        }
        None => None,
    };
    if selected.prefix.nodes.get() == 1 {
        let owner = match cut {
            Some((owner, edge, amount)) => unsafe { owner.split_retained(amount, edge) },
            None => unsafe { root.nodes.take::<_, true>(selected.first) },
        };
        drop(unsafe {
            prepared_suffix::<KEEP>(partition, destination, selected.next, selected.suffix, None)
        });
        return Ok(Source { state: State::Contiguous(owner) });
    }
    // SAFETY: the unchanged selection contains a multi-node prefix and a
    // nonempty suffix. Its original typed partition therefore owns a descriptor.
    let index = unsafe { partition.key.multi_index() };
    let split = match cut {
        Some((owner, edge, amount)) => Some(unsafe { owner.split_retained(amount, edge) }),
        None => None,
    };
    let original = mem::ManuallyDrop::new(unsafe { ptr::read(partition) });
    let (remaining, vacant) = unsafe { root.nodes.detached(selected.next) }.take();
    unsafe { ptr::write(destination, State::Contiguous(remaining)) };
    let split = match split {
        Some(owner) => unsafe { vacant.insert(owner).into_index() },
        None => { drop(vacant); slots::Index::NONE }
    };
    unsafe { root.nodes.set_next(selected.last, split) };
    let tail = if split == slots::Index::NONE { selected.last } else { split };
    let links = unsafe { ends::Exclusive::from_ends(selected.first, tail) };
    let handle = unsafe { ptr::read(&original.root) };
    Ok(Source {
        state: State::Prepared(unsafe { publish_prepared(handle, links, selected.prefix, Some(index)) }),
    })
}

/// # Safety
/// selected is this exclusive partition's unchanged proper prefix. The input
/// retains its original root edge even when its partition becomes empty later.
unsafe fn take_prepared<'d>(
    partition: &mut Prepared<'d>, selected: Selection<(), ContiguousBoundary<'d>>,
) -> Result<Sequence<'d>, segments::Error> {
    use buffer::raw::Retain as _;

    let pointer = ptr::from_ref(partition.root());
    let root = unsafe { &*pointer };
    let cut = match &selected.boundary {
        Some(boundary) => {
            // SAFETY: the typed selection retained this exact original owner.
            let owner = unsafe { &mut *boundary.source };
            let edge = owner.get_ref().owner().try_retain().map_err(segments::Error::Retain)?;
            Some((owner, edge, boundary.amount))
        }
        None => None,
    };
    if selected.prefix.nodes.get() == 1 {
        let owner = match cut {
            Some((owner, edge, amount)) => unsafe { owner.split_retained(amount, edge) },
            None => unsafe { root.nodes.take::<_, true>(selected.first) },
        };
        unsafe { set_prepared_suffix(partition, selected.next, selected.suffix, None) };
        return Ok(Sequence { state: SequenceState::Contiguous(owner) });
    }
    let handle = ContiguousPool::try_hold(root).map_err(segments::Error::Retain)?;
    root.nodes.check(capacity::Count::new(u32::from(cut.is_some())))
        .map_err(segments::Error::SegmentCapacity)?;
    let donor = if selected.suffix.nodes.get() == 1 {
        match partition.key.state() {
            Some(Occupied::Multi(index)) => Some(index),
            _ => None,
        }
    } else { None };
    if donor.is_none() {
        root.descriptors.check(capacity::Count::new(1)).map_err(segments::Error::ChainCapacity)?;
    }
    let split = match cut {
        Some((owner, edge, amount)) => {
            let owner = unsafe { owner.split_retained(amount, edge) };
            unsafe { slots::Vacant::insert_one(&root.nodes, owner).into_index() }
        }
        None => slots::Index::NONE,
    };
    unsafe { set_prepared_suffix(partition, selected.next, selected.suffix, donor) };
    unsafe { root.nodes.set_next(selected.last, split) };
    let tail = if split == slots::Index::NONE { selected.last } else { split };
    let links = unsafe { ends::Exclusive::from_ends(selected.first, tail) };
    Ok(Sequence { state: SequenceState::Prepared(unsafe { publish_prepared(handle, links, selected.prefix, donor) }) })
}

/// # Safety
/// destination is this partition's exact Source state. head and totals describe
/// its proper nonempty suffix; donor is its descriptor transferred to the prefix.
unsafe fn prepared_suffix<'d, const KEEP: bool>(
    partition: &mut Prepared<'d>,
    destination: *mut State<'d>,
    head: slots::Index,
    totals: Totals<()>,
    donor: Option<slots::Index>,
) -> Option<ContiguousPool<'d>> {
    let pointer = ptr::from_ref(partition.root());
    let root = unsafe { &*pointer };
    unsafe { set_prepared_suffix(partition, head, totals, donor) };
    if KEEP || totals.nodes.get() > 1 { return None; }
    let original = mem::ManuallyDrop::new(unsafe { ptr::read(partition) });
    let owner = unsafe { root.nodes.take::<_, true>(head) };
    unsafe { ptr::write(destination, State::Contiguous(owner)) };
    Some(unsafe { ptr::read(&original.root) })
}

/// # Safety
/// head and totals are this unchanged partition's proper suffix. Its nominated
/// descriptor, if any, transfers within the same retained root.
unsafe fn set_prepared_suffix<'d>(
    partition: &mut Prepared<'d>, head: slots::Index, totals: Totals<()>,
    donor: Option<slots::Index>,
) {
    let pointer = ptr::from_ref(partition.root());
    let root = unsafe { &*pointer };
    if let Some(Occupied::Multi(index)) = partition.key.state() {
        if totals.nodes.get() > 1 {
            let descriptor = unsafe { &mut *root.descriptors.value_ptr(index) };
            descriptor.links = unsafe { ends::Exclusive::from_ends(head, descriptor.links.tail_raw()) };
            descriptor.totals = totals;
            return;
        }
        if donor != Some(index) {
            drop(unsafe { root.descriptors.detached(index) });
        }
    }
    partition.key = Key::single(head);
}

/// # Safety
/// The selected Source and destination retain their original roots. All extra
/// nodes and any descriptor have been admitted, and split is this exact frontier.
unsafe fn take_selected<'d, const KEEP: bool>(
    source: &mut Source<'d>, output: &Header<'d>, selected: &Selection<NonZero<u32>, Boundary<'d>>,
    split: Option<Part<'d>>, donor: Option<slots::Index>,
) -> ends::Exclusive<slots::Index> {
    let input = root(source).map(ptr::from_ref);
    let split = match split {
        Some(part) => unsafe { slots::Vacant::insert_one(&output.nodes, part).into_index() },
        None => slots::Index::NONE,
    };
    let mut links = if split == slots::Index::NONE {
        ends::Exclusive::empty()
    } else { unsafe { ends::Exclusive::from_ends(split, split) } };
    let destination = &raw mut source.state;
    if let State::Prepared(partition) = &mut source.state {
        let pointer = ptr::from_ref(partition.root());
        let input = unsafe { &*pointer };
        let edge = unsafe {
            prepared_suffix::<KEEP>(partition, destination, selected.next, selected.suffix.plain(), None)
        };
        if selected.full_nodes != 0 {
            let reserve = unsafe { slots::Reserve::new(&output.nodes, capacity::Count::new(selected.full_nodes)) };
            unsafe { reserve.move_through::<false>(&input.nodes, selected.first, selected.last, &mut links) };
        }
        drop(edge);
        return links;
    }
    if let Some(pointer) = input {
        let input = unsafe { &*pointer };
        let edge = unsafe { suffix::<KEEP>(source, selected.next, selected.suffix, output, donor) };
        if selected.full_nodes != 0 {
            if ptr::eq(input, output) {
                unsafe { input.nodes.set_next(selected.last, split) };
                let tail = if split == slots::Index::NONE { selected.last } else { split };
                links = unsafe { ends::Exclusive::from_ends(selected.first, tail) };
            } else {
                let reserve = unsafe { slots::Reserve::new(&output.nodes, capacity::Count::new(selected.full_nodes)) };
                unsafe { reserve.move_through::<false>(&input.nodes, selected.first, selected.last, &mut links) };
            }
        }
        drop(edge);
    }
    links
}

/// # Safety
/// This proper nonempty suffix belongs to the original Source. A nominated donor
/// remains live only in output and will be overwritten by its sole new owner.
unsafe fn suffix<'d, const KEEP: bool>(source: &mut Source<'d>, head: slots::Index, totals: Totals<NonZero<u32>>, output: &Header<'d>, donor: Option<slots::Index>) -> Option<Pool<'d>> {
    let state_slot = &raw mut source.state;
    match &mut source.state {
        State::Mixed(chain) => {
            let root = chain.handle.header();
            if totals.nodes.get() > 1 {
                let descriptor = unsafe { &mut *root.descriptors.value_ptr(chain.index) };
                descriptor.links = unsafe { ends::Exclusive::from_ends(head, descriptor.links.tail_raw()) };
                descriptor.totals = totals;
                return None;
            }
            let original = mem::ManuallyDrop::new(unsafe { ptr::read(chain) });
            if !ptr::eq(root, output) || donor != Some(original.index) {
                drop(unsafe { root.descriptors.detached(original.index) });
            }
            let handle = unsafe { ptr::read(&original.handle) };
            if KEEP {
                unsafe { ptr::write(state_slot, State::Node(Chain { handle, index: head })) };
                None
            } else {
                let part = unsafe { root.nodes.take::<_, true>(head) };
                unsafe { ptr::write(state_slot, state(part)) };
                Some(handle)
            }
        }
        State::Node(chain) if !KEEP => {
            let original = mem::ManuallyDrop::new(unsafe { ptr::read(chain) });
            let part = unsafe { original.handle.header().nodes.take::<_, true>(original.index) };
            unsafe { ptr::write(state_slot, state(part)) };
            Some(unsafe { ptr::read(&original.handle) })
        }
        _ => None,
    }
}

/// # Safety
/// This original partition's descriptor, if any, was retired. index is its sole
/// live node and output retains this exact partition's original storage.
unsafe fn inline_prepared<'d>(
    partition: *mut Prepared<'d>, output: *mut State<'d>, index: slots::Index,
) {
    let root = unsafe { ptr::read(&(*partition).root) };
    let owner = unsafe { root.header().nodes.take::<_, true>(index) };
    unsafe { ptr::write(output, State::Contiguous(owner)) };
}

fn inline_node(source: &mut Source<'_>) {
    let state_slot = &raw mut source.state;
    match &mut source.state {
        State::Node(chain) => unsafe { inline_chain(chain, state_slot, chain.index) },
        State::Prepared(partition) => {
            if let Some(Occupied::Single(index)) = partition.key.state() {
                unsafe { inline_prepared(partition, state_slot, index) };
            }
        }
        _ => {}
    }
}

enum Cut<'a, 'd> {
    Contiguous {
        source: &'a mut storage::NonEmpty<resident::Shared<'d>>,
        edge: resident::State<'d>,
        amount: NonZero<usize>,
    },
    Ranges {
        source: &'a mut ranges::Owned<'d>,
        edge: raw::Owner<ranges::Header<'d>>,
        end: u32,
        finish: u32,
        next: u32,
        start: u32,
        amount: NonZero<usize>,
    },
}

impl<'a, 'd> Cut<'a, 'd> {
    fn commit(self) -> Part<'d> {
        match self {
            Self::Contiguous { source, edge, amount } => {
                // SAFETY: this retained edge and strict prefix still borrow the exact original owner.
                Part::Contiguous(unsafe { source.split_retained(amount, edge) })
            }
            Self::Ranges { source, edge, end, finish, next, start, amount } => {
                let prefix = ranges::Owned {
                    owner: edge,
                    first: source.first,
                    end,
                    start: source.start,
                    finish,
                    len: amount.get(),
                };
                source.first = next;
                source.start = start;
                source.len -= amount.get();
                Part::Ranges(prefix)
            }
        }
    }
}

impl<'d, const MANY: bool> Chain<'d, MANY> {
    /// # Safety
    /// The caller owns this initialized chain's sole destruction right and
    /// must not access or drop it after this call. The admitted sums fit total.
    pub(super) unsafe fn release(&mut self, total: &mut Charge) {
        let root = self.handle.header();
        if MANY {
            // SAFETY: this owner retains the original complete partition and its descriptor.
            let descriptor = unsafe { root.descriptors.detached(self.index) };
            super::hold::consume(unsafe {
                slots::Drain::new(&root.nodes, descriptor.get().links.head_raw())
            }, total);
            drop(descriptor);
        } else {
            let node = unsafe { root.nodes.detached(self.index) };
            super::hold::Group::from(node.get()).charge(total);
            drop(node);
        }
        // SAFETY: nodes and descriptor were consumed, leaving this original edge alone.
        unsafe { ptr::drop_in_place(&mut self.handle) };
    }
}

impl<const MANY: bool> Drop for Chain<'_, MANY> {
    fn drop(&mut self) {
        // SAFETY: the static phase retains this exact complete partition.
        unsafe { clear::<MANY, _, _>(self.handle.header(), self.index) };
    }
}

/// # Safety
/// Both partitions belong to these retained roots and all destination credits
/// are admitted. A reused descriptor belongs to the same output root. Conversion
/// returns normally without observing, changing, or reentering either store.
pub(super) unsafe fn move_links<S, T, L, R>(
    input: &super::pool::Header<S, L>,
    links: ends::Exclusive<slots::Index>,
    input_descriptor: Option<slots::Index>,
    output: &super::pool::Header<T, R>,
    output_descriptor: Option<slots::Index>,
) -> ends::Exclusive<slots::Index>
where
    T: From<S>,
{
    let same = ptr::addr_eq(input, output);
    let links = if same {
        links
    } else {
        let nodes = match input_descriptor {
            Some(index) => unsafe { input.descriptors.value(index) }.totals.nodes.get(),
            None => 1,
        };
        unsafe {
            slots::Reserve::new(&output.nodes, capacity::Count::new(nodes))
                .move_from(&input.nodes, links)
        }
    };
    if let Some(index) = input_descriptor
        && (!same || output_descriptor != Some(index))
    {
        // SAFETY: every node has transferred out of this original descriptor.
        drop(unsafe { input.descriptors.detached(index) });
    }
    links
}

/// # Safety
/// This static phase owns the initialized single node or complete descriptor
/// partition at index in this retained root.
pub(super) unsafe fn clear<const MANY: bool, T, L>(
    root: &super::pool::Header<T, L>,
    index: slots::Index,
) {
    if MANY {
        let descriptor = unsafe { root.descriptors.detached(index) };
        drop(unsafe { slots::Drain::new(&root.nodes, descriptor.get().links.head_raw()) });
        drop(descriptor);
    } else {
        drop(unsafe { root.nodes.detached(index) });
    }
}

fn state(part: Part<'_>) -> State<'_> {
    match part {
        Part::Contiguous(part) => State::Contiguous(part),
        Part::Ranges(part) => State::Ranges(part),
    }
}
