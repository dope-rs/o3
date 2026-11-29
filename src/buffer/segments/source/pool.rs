use std::{alloc::Layout, mem, num::NonZero, ptr};

use super::chain::{Descriptor, Totals};
use crate::{
    alloc,
    buffer::{
        self, hold, resident,
        segments::{self, assembly::total, key::Key, queue},
        storage,
    },
    depot::{
        arena::linked::{fifo::ends, slots},
        capacity,
        raw::Proof,
    },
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

impl<T, L> Header<T, L> {
    pub fn try_new(plan: segments::Plan) -> Result<raw::Owner<Self>, alloc::Error> {
        if plan.chains > plan.segments / 2 {
            return Err(alloc::Overflow.into());
        }
        Self::allocate(Allocation::try_new(plan)?)
    }

    pub fn capacity(&self) -> segments::Plan {
        segments::Plan {
            segments: self.nodes.capacity().len(),
            chains: self.descriptors.capacity().len(),
        }
    }

    pub fn available(&self) -> segments::Plan {
        segments::Plan {
            segments: self.nodes.available(),
            chains: self.descriptors.available(),
        }
    }

    pub fn is_idle(&self) -> bool {
        self.available() == self.capacity()
    }

    pub fn try_hold(&self) -> Result<raw::Owner<Self>, rc::Error> {
        unsafe { raw::Edge::try_retain(self) }?;
        Ok(unsafe { raw::Owner::from_raw(ptr::NonNull::from(self)) })
    }

    pub(super) fn try_reserve(
        current: u32,
        required: NonZero<u32>,
    ) -> Result<raw::Owner<Self>, alloc::Error> {
        let required = required.get() as usize;
        let capacity = alloc::raw::Layout::<slots::Node<T>>::reserve(current as usize, required)
            .min(u32::MAX as usize);
        let allocation = match Allocation::try_new(segments::Plan {
            segments: capacity,
            chains: 1,
        }) {
            Ok(allocation) => allocation,
            Err(error) if capacity == required => return Err(error.into()),
            Err(_) => Allocation::try_new(segments::Plan {
                segments: required,
                chains: 1,
            })?,
        };
        Self::allocate(allocation)
    }

    fn allocate(allocation: Allocation<T, L>) -> Result<raw::Owner<Self>, alloc::Error> {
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
        Ok(unsafe { raw::Owner::from_raw(pointer) })
    }
}

impl<'d> Header<storage::NonEmpty<resident::Shared<'d>>> {
    /// # Safety
    /// root is the disjoint uninitialized final edge field and key is its EMPTY key.
    pub unsafe fn try_retain<S: hold::raw::Retain<'d> + ?Sized, E>(
        &self,
        view: buffer::View<'_, S>,
        budget: &resident::Budget<'d>,
        choice: bool,
        root: &mut mem::MaybeUninit<raw::Owner<Self>>,
        key: &mut Key,
    ) -> Result<(), E>
    where
        E: From<segments::Error> + From<hold::Error>,
    {
        if view.is_empty() {
            return Ok(());
        }
        let node = self
            .nodes
            .vacant()
            .ok_or(segments::Error::SegmentCapacity(capacity::Shortage::ONE))?;
        let edge = self.try_hold().map_err(segments::Error::Retain)?;
        let mut owner = mem::MaybeUninit::<resident::Shared<'d>>::uninit();
        if choice {
            S::try_retain(view, budget, &mut owner)?;
        } else {
            S::try_copy(view, budget, &mut owner)?;
        }
        // The trait initializes on success; the original view was nonempty.
        let owner = unsafe { storage::NonEmpty::assume(owner.assume_init()) };
        let index = unsafe { node.insert(owner).into_index() };
        root.write(edge);
        *key = Key::single(index);
        Ok(())
    }
}

impl<'d> Header<storage::NonEmpty<resident::Shared<'d>>> {
    /// # Safety
    /// root is the disjoint uninitialized final edge field and key is EMPTY.
    pub unsafe fn try_bound<C>(
        &self,
        source: &queue::Slice<'_, C>,
        retain: &hold::Retention<C>,
        policy: hold::Policy,
        root: &mut mem::MaybeUninit<raw::Owner<Self>>,
        key: &mut Key,
    ) -> Result<(), queue::RetainError>
    where
        C: buffer::raw::Segment + buffer::raw::Convert<resident::Shared<'d>>,
    {
        let (count, logical) = if source.end as usize == source.queue.len() {
            let first = if source.start == 0 {
                source.queue.cursor()
            } else {
                unsafe { source.queue.cursor().at(source.start) }
            };
            (
                segments::Count::new(source.queue.segments() as u32 - first.segment),
                first.start,
            )
        } else {
            (segments::Count::new(source.views(0, 0).count() as u32), 0)
        };
        if count.is_empty() {
            return Ok(());
        }
        let first = if logical == 0 {
            0
        } else {
            source.queue.segments() as u32 - count.into_raw()
        };
        let mut reserve =
            slots::Reserve::try_new(&self.nodes, capacity::Count::new(count.into_raw()))
                .map_err(segments::Error::SegmentCapacity)?;
        let descriptor = if count.is_many() {
            Some(
                self.descriptors
                    .vacant()
                    .ok_or(segments::Error::ChainCapacity(capacity::Shortage::ONE))?,
            )
        } else {
            None
        };
        let edge = self.try_hold().map_err(segments::Error::Retain)?;
        let mut links = ends::Exclusive::empty();
        let mut resident = 0usize;
        for view in source.views(first, logical) {
            let logical = view.len();
            let result = if policy.choose_nonzero(logical, view.get_ref().source) {
                view.try_retain()
                    .map_err(segments::Error::Retain)
                    .map_err(queue::RetainError::from)
            } else {
                let input = unsafe {
                    buffer::raw::Slices::new(
                        NonZero::new_unchecked(logical.get() as u32),
                        [view.get_ref().as_slice()],
                    )
                };
                retain.try_item(input).map_err(queue::RetainError::Copy)
            };
            let owner = match result {
                Ok(owner) => owner,
                Err(error) => {
                    drop(reserve);
                    drop(unsafe { slots::Drain::new(&self.nodes, links.head_raw()) });
                    return Err(error);
                }
            };
            resident = match total::Error::resident(resident, buffer::Residency::resident(&owner)) {
                Ok(resident) => resident,
                Err(error) => {
                    drop(owner);
                    drop(reserve);
                    drop(unsafe { slots::Drain::new(&self.nodes, links.head_raw()) });
                    return Err(segments::Error::from(error).into());
                }
            };
            let owner = buffer::raw::Convert::into(owner.into_storage());
            let owner = unsafe { storage::NonEmpty::assume(owner) };
            let index =
                unsafe { slots::Reserve::claim(Proof::new(&mut reserve), owner).into_index() };
            unsafe { links.append_end(&self.nodes, index) };
        }
        let selected = match descriptor {
            Some(descriptor) => {
                let count = unsafe { NonZero::new_unchecked(count.into_raw()) };
                let totals = Totals {
                    logical: (),
                    nodes: count,
                    len: unsafe { NonZero::new_unchecked(source.len()) },
                    resident,
                };
                Key::multi(unsafe { descriptor.insert(Descriptor { links, totals }).into_index() })
            }
            None => Key::single(links.head_raw()),
        };
        root.write(edge);
        *key = selected;
        Ok(())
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
        Ok(Self {
            bundle,
            nodes,
            descriptors,
        })
    }
}

type Fields<T, L> = alloc::raw::Bundle<
    alloc::raw::Tail<
        alloc::raw::Tail<alloc::raw::Layout<Header<T, L>>, slots::Node<T>>,
        slots::Node<Descriptor<L>>,
    >,
>;
