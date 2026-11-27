use std::{alloc::Layout, borrow::Borrow, marker::PhantomData, mem::ManuallyDrop, num::NonZero, ptr};

use super::{Part, Source, State, chain::{Chain, Descriptor, Prefix, Totals}};
use crate::{
    alloc,
    buffer::{self, hold::{self, scope}, resident, segments::{self, assembly::total, key::{Key, Occupied}, queue}, storage},
    depot::{arena::linked::{self, fifo::ends, slots}, capacity, raw::Proof},
    mem::{raw, rc},
};

#[derive(Debug)]
pub struct Header<T, L = ()> {
    allocation: Layout,
    refs: raw::Count,
    pub(super) nodes: slots::Store<T>,
    pub(super) descriptors: slots::Store<Descriptor<L>>,
}

// SAFETY: every published edge belongs to this header's one reference domain.
unsafe impl<T, L> raw::Edge for Header<T, L> {
    fn count(&self) -> &raw::Count {
        &self.refs
    }
}

// SAFETY: the terminal edge owns the header and both original linked-slot tails.
unsafe impl<T, L> raw::Target for Header<T, L> {
    unsafe fn destroy(mut pointer: ptr::NonNull<Self>) {
        // SAFETY: no chain or header loan remains after the last edge.
        unsafe {
            let header = pointer.as_mut();
            if header.nodes.available() != header.nodes.capacity().len() {
                header.nodes.drop_values();
            }
            header.descriptors.drop_values();
            alloc::raw::LayoutExt::deallocate(header.allocation, pointer);
        }
    }
}

#[derive(Debug)]
pub struct Pool<T, L = ()> {
    owner: raw::Owner<Header<T, L>>,
}

impl<T, L> Pool<T, L> {
    pub fn try_new(plan: segments::Plan) -> Result<Self, alloc::Error> {
        if plan.chains > plan.segments / 2 {
            return Err(alloc::Overflow.into());
        }
        Self::allocate(Allocation::try_new(plan)?)
    }

    pub fn capacity(&self) -> segments::Plan {
        segments::Plan {
            segments: self.header().nodes.capacity().len(),
            chains: self.header().descriptors.capacity().len(),
        }
    }

    pub fn available(&self) -> segments::Plan {
        segments::Plan {
            segments: self.header().nodes.available(),
            chains: self.header().descriptors.available(),
        }
    }

    pub fn is_idle(&self) -> bool { self.available() == self.capacity() }

    pub fn scoped(&self) -> Partition<T, L, &Header<T, L>> {
        Partition::new(self.header())
    }

    pub fn into_partition(self) -> Partition<T, L, Self> {
        Partition::new(self)
    }

    pub fn try_partition(&self) -> Result<Partition<T, L, Self>, rc::Error> {
        Ok(self.try_clone()?.into_partition())
    }

    pub(super) fn header(&self) -> &Header<T, L> {
        self.owner.get()
    }

    pub(super) fn try_clone(&self) -> Result<Self, rc::Error> {
        Self::try_hold(self.header())
    }

    pub(super) fn try_hold(header: &Header<T, L>) -> Result<Self, rc::Error> {
        // SAFETY: this borrow retains the original live edge of this exact header.
        unsafe { raw::Edge::try_retain(header) }?;
        Ok(Self { owner: unsafe { raw::Owner::from_raw(ptr::NonNull::from(header)) } })
    }

    pub(super) fn try_reserve(current: u32, required: NonZero<u32>) -> Result<Self, alloc::Error> {
        let required = required.get() as usize;
        let capacity = alloc::raw::Layout::<slots::Node<T>>::reserve(current as usize, required)
            .min(u32::MAX as usize);
        let allocation = match Allocation::try_new(segments::Plan { segments: capacity, chains: 1 }) {
            Ok(allocation) => allocation,
            Err(error) if capacity == required => return Err(error.into()),
            Err(_) => Allocation::try_new(segments::Plan { segments: required, chains: 1 })?,
        };
        Self::allocate(allocation)
    }

    fn allocate(allocation: Allocation<T, L>) -> Result<Self, alloc::Error> {
        let layout = allocation.bundle.layout();
        let fields = allocation.bundle.try_allocate()?;
        let pointer = fields.prior().prior().root();
        // SAFETY: these admitted tails have the exact element types and capacities.
        let header = unsafe {
            Header {
                allocation: layout,
                refs: raw::Count::one(),
                nodes: slots::Store::new(fields.prior().tail(), allocation.nodes),
                descriptors: slots::Store::new(fields.tail(), allocation.descriptors),
            }
        };
        // SAFETY: the uniquely owned header prefix is aligned and uninitialized.
        unsafe { pointer.write(header) };
        Ok(Self {
            // SAFETY: the initial edge now owns this initialized allocation.
            owner: unsafe { raw::Owner::from_raw(pointer) },
        })
    }
}

impl<T, L> Borrow<Header<T, L>> for Pool<T, L> {
    fn borrow(&self) -> &Header<T, L> {
        self.header()
    }
}

#[derive(Debug)]
pub struct Partition<T, L, H: Borrow<Header<T, L>>> {
    pub(super) root: H,
    pub(super) key: Key,
    marker: PhantomData<fn() -> (T, L)>,
}

impl<T, L, H: Borrow<Header<T, L>>> Partition<T, L, H> {
    fn new(root: H) -> Self {
        Self { root, key: Key::EMPTY, marker: PhantomData }
    }

    /// # Safety
    /// The key transfers the sole partition ownership in this exact root.
    pub(super) unsafe fn from_parts(root: H, key: Key) -> Self {
        Self { root, key, marker: PhantomData }
    }

    pub(super) fn root(&self) -> &Header<T, L> {
        self.root.borrow()
    }

    pub fn is_empty(&self) -> bool {
        self.key.is_empty()
    }

    pub(super) fn head(&self) -> slots::Index {
        match self.key.state() {
            None => slots::Index::NONE,
            Some(Occupied::Single(index)) => index,
            // SAFETY: this key owns this exact live descriptor.
            Some(Occupied::Multi(index)) => unsafe { self.root().descriptors.value(index) }.links.head_raw(),
        }
    }

    pub(super) fn front(&self) -> Option<&T> {
        let index = self.head();
        index.get()?;
        // SAFETY: this unchanged owner retains the live front in its original store.
        Some(unsafe { self.root().nodes.value(index) })
    }

    /// # Safety
    /// The index is a live member of this partition or its absent successor.
    pub(super) unsafe fn parts_from(&self, index: slots::Index) -> linked::Iter<'_, T> {
        // SAFETY: the partition borrow retains this exact immutable chain.
        unsafe { linked::Iter::new(&self.root().nodes, index) }
    }

    pub fn clear(&mut self) {
        let key = std::mem::replace(&mut self.key, Key::EMPTY);
        let root = self.root.borrow();
        match key.state() {
            None => {}
            // SAFETY: removing the sole key transfers the original detached node.
            Some(Occupied::Single(index)) => unsafe { super::chain::clear::<false, _, _>(root, index) },
            // SAFETY: the removed key transfers this complete original partition.
            Some(Occupied::Multi(index)) => unsafe { super::chain::clear::<true, _, _>(root, index) },
        }
    }

    /// # Safety
    /// Every node and descriptor has already transferred or retired.
    pub(super) unsafe fn release_empty(self) {
        let owner = ManuallyDrop::new(self);
        // SAFETY: only the original root handle remains owned here.
        drop(unsafe { ptr::read(&owner.root) });
    }
}

impl<T, L, H: Borrow<Header<T, L>>> Drop for Partition<T, L, H> {
    fn drop(&mut self) {
        self.clear();
    }
}

impl<'d, H: Borrow<Header<storage::NonEmpty<resident::Shared<'d>>>>>
    Partition<storage::NonEmpty<resident::Shared<'d>>, (), H>
{
    pub(super) fn totals(&self) -> Option<Totals<()>> {
        match self.key.state()? {
            Occupied::Single(index) => {
                // SAFETY: this unchanged key owns the exact initialized node.
                let owner = unsafe { self.root().nodes.value(index) };
                Some(Totals {
                    nodes: NonZero::<u32>::MIN,
                    logical: (),
                    len: owner.len().get(),
                    resident: buffer::Residency::resident(owner),
                })
            }
            // SAFETY: the descriptor belongs to this unchanged partition.
            Occupied::Multi(index) => Some(unsafe { self.root().descriptors.value(index) }.totals),
        }
    }

    pub fn len(&self) -> usize { self.totals().map_or(0, |total| total.len) }

    pub fn count(&self) -> segments::Count {
        self.totals().map_or(segments::Count::EMPTY, |total| segments::Count::new(total.nodes.get()))
    }

    pub fn resident(&self) -> usize { self.totals().map_or(0, |total| total.resident) }

    pub fn contiguous(&self) -> Option<&[u8]> {
        match self.key.state() {
            None => Some(&[]),
            // SAFETY: the single key retains the original nonempty extent.
            Some(Occupied::Single(index)) => Some(unsafe { self.root().nodes.value(index) }.as_ref()),
            Some(Occupied::Multi(_)) => None,
        }
    }

    pub fn segments(&self) -> super::view::Contiguous<'_, 'd> {
        // SAFETY: this immutable partition retains all nodes from its current head.
        super::view::Contiguous::new(unsafe { self.parts_from(self.head()) })
    }

    pub fn try_push(&mut self, owner: resident::Shared<'d>) -> Result<(), crate::mem::Rejected<resident::Shared<'d>, segments::Error>> {
        let owner = match storage::NonEmpty::try_new(owner) {
            Ok(owner) => owner,
            Err(_) => return Ok(()),
        };
        match self.try_insert(owner) {
            Ok(()) => Ok(()),
            Err(rejected) => {
                let (owner, error) = rejected.into_parts();
                Err(crate::mem::Rejected::new(owner.into_storage(), error))
            }
        }
    }

    pub fn try_insert(&mut self, owner: storage::NonEmpty<resident::Shared<'d>>) -> Result<(), crate::mem::Rejected<storage::NonEmpty<resident::Shared<'d>>, segments::Error>> {
        enum Target<'a> {
            Empty,
            Single(slots::Index, slots::Vacant<Descriptor, &'a slots::Store<Descriptor>>),
            Multi(slots::Index),
        }
        let totals = match self.growth(&owner) {
            Ok(totals) => totals,
            Err(error) => return Err(crate::mem::Rejected::new(owner, error.into())),
        };
        let root = self.root.borrow();
        if let Err(error) = root.nodes.check(capacity::Count::new(1)) {
            return Err(crate::mem::Rejected::new(owner, segments::Error::SegmentCapacity(error)));
        }
        let target = match self.key.state() {
            None => Target::Empty,
            Some(Occupied::Single(first)) => match root.descriptors.vacant() {
                Some(descriptor) => Target::Single(first, descriptor),
                None => return Err(crate::mem::Rejected::new(owner, segments::Error::ChainCapacity(capacity::Shortage::ONE))),
            },
            Some(Occupied::Multi(index)) => Target::Multi(index),
        };
        // SAFETY: the original store admitted this node; no intervening operation can consume it.
        let index = unsafe { slots::Vacant::insert_one(&root.nodes, owner).into_index() };
        match target {
            Target::Empty => self.key = Key::single(index),
            Target::Single(first, descriptor) => {
                // SAFETY: both nodes belong to this private partition and the new node has no successor.
                unsafe { root.nodes.set_next(first, index) };
                let links = unsafe { ends::Exclusive::from_ends(first, index) };
                self.key = Key::multi(unsafe { descriptor.insert(Descriptor { links, totals }).into_index() });
            }
            Target::Multi(key) => {
                // SAFETY: this exclusive partition owns the descriptor and the admitted new node.
                let descriptor = unsafe { &mut *root.descriptors.value_ptr(key) };
                unsafe { descriptor.links.append_end(&root.nodes, index) };
                descriptor.totals = totals;
            }
        }
        Ok(())
    }

    fn growth(&self, owner: &storage::NonEmpty<resident::Shared<'d>>) -> Result<Totals<()>, total::Error> {
        let prior = self.totals();
        let count = prior.map_or(0, |total| total.nodes.get());
        let nodes = NonZero::<u32>::MIN.checked_add(count).ok_or(total::Error::Count(segments::assembly::Overflow {
            current: segments::Count::new(count), added: segments::Count::ONE,
        }))?;
        let len = total::Error::logical(prior.map_or(0, |total| total.len), owner.len().get())?;
        let resident = total::Error::resident(prior.map_or(0, |total| total.resident), buffer::Residency::resident(owner))?;
        Ok(Totals { nodes, logical: (), len, resident })
    }

    pub fn pop(&mut self) -> Option<storage::NonEmpty<resident::Shared<'d>>> {
        let key = self.key.state()?;
        let root = self.root.borrow();
        let head = match key {
            Occupied::Single(index) => {
                self.key = Key::EMPTY;
                index
            }
            Occupied::Multi(index) => {
                // SAFETY: the original key owns this descriptor and its linked nodes.
                let descriptor = unsafe { &mut *root.descriptors.value_ptr(index) };
                let head = descriptor.links.head_raw();
                if descriptor.totals.nodes.get() == 2 {
                    self.key = Key::single(descriptor.links.tail_raw());
                    drop(unsafe { root.descriptors.detached(index) });
                } else {
                    let owner = unsafe { root.nodes.value(head) };
                    unsafe { descriptor.remove_front(root.nodes.next(head), owner.len().get(), buffer::Residency::resident(owner)) };
                }
                head
            }
        };
        // SAFETY: the original partition no longer owns this exact live front.
        Some(unsafe { root.nodes.take::<_, true>(head) })
    }

    pub fn try_drain(&mut self, target: &mut buffer::write::Spare<'_>) -> Result<(), buffer::write::consume::Error> {
        use buffer::raw::SliceExt as _;

        let Some(key) = self.key.state() else { return Ok(()); };
        let root = self.root.borrow();
        let len = match key {
            // SAFETY: this exclusive key retains the exact original live owner.
            Occupied::Single(index) => unsafe { root.nodes.value(index) }.len().get(),
            Occupied::Multi(index) => unsafe { root.descriptors.value(index) }.totals.len,
        };
        buffer::write::consume::Error::check(len, target.remaining())?;
        // SAFETY: the single admission covers the complete unchanged partition.
        let pointer = unsafe { target.pointer.as_ptr().add(target.len()).cast::<u8>() };
        self.key = Key::EMPTY;
        match key {
            Occupied::Single(index) => {
                let owner = unsafe { root.nodes.detached(index) };
                unsafe { owner.get().as_ref().copy_to(pointer) };
            }
            Occupied::Multi(index) => {
                let descriptor = unsafe { root.descriptors.detached(index) };
                let nodes = unsafe { slots::Drain::new(&root.nodes, descriptor.get().links.head_raw()) };
                unsafe { copy_nodes(nodes, pointer) };
                drop(descriptor);
            }
        }
        target.len += len as u32;
        Ok(())
    }
}

/// # Safety
/// The destination is disjoint and admitted for all bytes in this exact drain.
pub(in crate::buffer::segments) unsafe fn copy_nodes<T: AsRef<[u8]>>(nodes: slots::Drain<'_, T>, mut pointer: *mut u8) {
    use buffer::raw::SliceExt as _;

    for owner in nodes {
        let bytes = owner.get().as_ref();
        // SAFETY: each original node remains live until its admitted copy completes.
        unsafe {
            bytes.copy_to(pointer);
            pointer = pointer.add(bytes.len());
        }
    }
}

impl<'d> Partition<storage::NonEmpty<resident::Shared<'d>>, (), Pool<storage::NonEmpty<resident::Shared<'d>>>> {
    /// # Safety
    /// The destination is the Source state exclusively owning this nonempty partition.
    pub(super) unsafe fn take_contiguous(&mut self, destination: *mut State<'d>) -> std::ops::ControlFlow<resident::Shared<'d>, usize> {
        // SAFETY: State::Prepared is published only after its owner is known nonempty.
        let index = match unsafe { self.key.occupied() } {
            Occupied::Single(index) => index,
            Occupied::Multi(index) => {
                // SAFETY: the same key owns this initialized descriptor.
                return std::ops::ControlFlow::Continue(unsafe { self.root().descriptors.value(index) }.totals.len);
            }
        };
        // SAFETY: this exact key owns the initialized node and its one return right.
        let owner = unsafe { self.root().nodes.take::<_, true>(index) };
        let original = ManuallyDrop::new(unsafe { ptr::read(self) });
        unsafe { ptr::write(destination, State::Empty) };
        // SAFETY: its node was returned above; only the original root edge remains.
        drop(unsafe { ptr::read(&original.root) });
        std::ops::ControlFlow::Break(owner.into_storage())
    }
}

impl<'d, H: Borrow<Header<storage::NonEmpty<resident::Shared<'d>>>>> Partition<storage::NonEmpty<resident::Shared<'d>>, (), H> {
    /// # Safety
    /// The caller owns this initialized partition's sole destruction right and
    /// must not access or drop it after this call. The admitted sums fit total.
    pub(super) unsafe fn release(&mut self, total: &mut hold::Charge) {
        let root = self.root();
        match self.key.state() {
            None => {}
            // SAFETY: the consumed partition retains its full original linked run.
            Some(Occupied::Single(index)) => super::hold::consume(unsafe { slots::Drain::new(&root.nodes, index) }, total),
            Some(Occupied::Multi(index)) => {
                let descriptor = unsafe { root.descriptors.detached(index) };
                super::hold::consume(unsafe { slots::Drain::new(&root.nodes, descriptor.get().links.head_raw()) }, total);
                drop(descriptor);
            }
        }
        // SAFETY: the nodes and descriptor were retired above, before the root edge.
        unsafe { ptr::drop_in_place(&mut self.root) };
    }
}

impl<'d> Pool<Part<'d>, NonZero<u32>> {

    pub fn usage(&self, source: &Source<'_>) -> segments::Plan {
        match &source.state {
            State::Node(chain) if ptr::addr_eq(self.header(), chain.handle.header()) => segments::Plan { segments: 1, chains: 0 },
            State::Mixed(chain) if ptr::addr_eq(self.header(), chain.handle.header()) => segments::Plan { segments: chain.totals().nodes.get() as usize, chains: 1 },
            _ => segments::Plan { segments: 0, chains: 0 },
        }
    }

    pub fn try_append(&self, target: &mut Source<'d>, source: &mut Source<'d>) -> Result<(), segments::Error> {
        Chain::append_in(self, target, source)
    }

    pub fn try_move(&self, input: &mut Source<'d>, target: &mut Source<'d>, len: usize) -> Result<(), segments::Error> {
        Prefix::<0>::new(input, len).map_err(segments::Error::Boundary)?.move_to(self, target)
    }

    pub fn try_retain<R, E>(&self, source: scope::Bound<'_, 'd, R>) -> Result<Source<'d>, E>
    where
        R: hold::raw::Retain<'d>,
        E: From<segments::Error> + From<hold::Error>,
    {
        if source.is_empty() { return Ok(Source::EMPTY); }
        let node = self.header().nodes.vacant().ok_or(segments::Error::SegmentCapacity(capacity::Shortage::ONE))?;
        let handle = self.try_clone().map_err(segments::Error::Retain)?;
        let owner = source.try_into()?;
        // SAFETY: this bound was nonempty, and its Retain contract preserves the admitted extent.
        let part = Part::Contiguous(unsafe { storage::NonEmpty::assume(owner) });
        let index = unsafe { node.insert(part).into_index() };
        Ok(Source { state: State::Node(Chain { handle, index }) })
    }

    pub(in crate::buffer::segments) fn try_build<'source, C>(
        &self, source: &queue::Slice<'source, C>, count: segments::Count,
        first: u32, logical: u32, retain: &hold::Retention<C>, policy: hold::Policy,
    ) -> Result<Source<'d>, queue::RetainError>
    where
        C: buffer::raw::Segment + buffer::raw::Convert<resident::Shared<'d>>,
    {
        if count.is_empty() { return Ok(Source::EMPTY); }
        let root = self.header();
        let mut reserve = slots::Reserve::try_new(&root.nodes, capacity::Count::new(count.into_raw()))
            .map_err(segments::Error::SegmentCapacity)?;
        let descriptor = if count.is_many() {
            Some(root.descriptors.vacant().ok_or(segments::Error::ChainCapacity(capacity::Shortage::ONE))?)
        } else { None };
        let handle = self.try_clone().map_err(segments::Error::Retain)?;
        let mut links = ends::Exclusive::empty();
        let mut resident = 0usize;
        for view in source.views(first, logical) {
            let logical = view.len();
            let result = if policy.allows_share(logical, || buffer::Residency::resident(view.get_ref().source)) {
                view.try_retain().map_err(segments::Error::Retain).map_err(queue::RetainError::from)
            } else {
                // SAFETY: the unchanged queue range is u32-bounded and this view supplies these exact bytes.
                let input = unsafe { buffer::raw::Slices::new(NonZero::new_unchecked(logical.get() as u32), [view.get_ref().as_slice()]) };
                retain.try_item(input).map_err(queue::RetainError::Copy)
            };
            let owner = match result {
                Ok(owner) => owner,
                Err(error) => {
                    drop(reserve);
                    // SAFETY: only this private prefix owns these initialized nodes.
                    drop(unsafe { slots::Drain::new(&root.nodes, links.head_raw()) });
                    return Err(error);
                }
            };
            let measured = match total::Error::resident(resident, buffer::Residency::resident(&owner)) {
                Ok(measured) => measured,
                Err(error) => {
                    drop(owner);
                    drop(reserve);
                    drop(unsafe { slots::Drain::new(&root.nodes, links.head_raw()) });
                    return Err(segments::Error::from(error).into());
                }
            };
            resident = measured;
            let owner = buffer::raw::Convert::into(owner.into_storage());
            // SAFETY: Convert preserves the admitted nonempty range, backing, and lifetime.
            let part = Part::Contiguous(unsafe { storage::NonEmpty::assume(owner) });
            // SAFETY: each unchanged source view consumes exactly one outstanding node credit.
            let index = unsafe { slots::Reserve::claim(Proof::new(&mut reserve), part).into_index() };
            unsafe { links.append_end(&root.nodes, index) };
        }
        let state = match descriptor {
            Some(descriptor) => {
                // SAFETY: the input count is nonzero and every view emitted one physical part.
                let count = unsafe { NonZero::new_unchecked(count.into_raw()) };
                let totals = Totals { logical: count, nodes: count, len: source.len(), resident };
                let index = unsafe { descriptor.insert(Descriptor { links, totals }).into_index() };
                State::Mixed(Chain { handle, index })
            }
            None => State::Node(Chain { handle, index: links.head_raw() }),
        };
        Ok(Source { state })
    }

}

struct Allocation<T, L> {
    bundle: Fields<T, L>,
    nodes: slots::Capacity<T>,
    descriptors: slots::Capacity<Descriptor<L>>,
}

impl<T, L> Allocation<T, L> {
    fn try_new(plan: segments::Plan) -> Result<Self, alloc::Overflow> {
        let nodes = slots::Capacity::new(plan.segments)?;
        let descriptors = slots::Capacity::new(plan.chains)?;
        let bundle = alloc::raw::Bundle::try_root::<Header<T, L>>(1)?
            .try_tail::<slots::Node<T>>(nodes.len())?
            .try_tail::<slots::Node<Descriptor<L>>>(descriptors.len())?;
        Ok(Self { bundle, nodes, descriptors })
    }
}

type Fields<T, L> = alloc::raw::Bundle<
    alloc::raw::Tail<
        alloc::raw::Tail<alloc::raw::Layout<Header<T, L>>, slots::Node<T>>,
        slots::Node<Descriptor<L>>,
    >,
>;
