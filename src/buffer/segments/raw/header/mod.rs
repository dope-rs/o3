use crate::{
    alloc,
    buffer::{
        self, hold, resident,
        segments::{
            self,
            assembly::{self, total},
            queue,
        },
        storage,
    },
    depot::{
        self,
        arena::linked::{self, fifo::ends},
        capacity,
    },
    mem::{self, rc},
};
use std::{alloc::Layout, mem::MaybeUninit, num::NonZero, ptr};

mod totals;
pub(super) use totals::{Descriptor, Logical, Totals};

pub(in crate::buffer::segments) enum Space {
    Nodes(capacity::Shortage),
    Descriptors(capacity::Shortage),
}

impl Space {
    pub(super) fn reserve<T, L>(
        self,
        current: u32,
        count: NonZero<u32>,
    ) -> Result<mem::raw::Owner<Header<T, L>>, assembly::Error> {
        match Header::<T, L>::try_reserve(current, count) {
            Ok(root) => Ok(root),
            Err(err) => Err(match self {
                Self::Nodes(shortage) => assembly::Error::Nodes {
                    shortage,
                    allocation: err,
                },
                Self::Descriptors(shortage) => assembly::Error::Descriptors {
                    shortage,
                    allocation: err,
                },
            }),
        }
    }
}

#[derive(Debug)]
pub struct Header<T, L = ()> {
    block: Layout,
    refs: mem::raw::Count,
    pub(super) nodes: linked::raw::Store<T>,
    pub(super) rows: linked::raw::Store<super::Descriptor<L>>,
}

// SAFETY: every published edge belongs to this header's one reference domain.
unsafe impl<T, L> mem::raw::Edge for Header<T, L> {
    fn count(&self) -> &mem::raw::Count {
        &self.refs
    }
}

// SAFETY: the terminal edge owns the header and both original linked-slot tails.
unsafe impl<T, L> mem::raw::Target for Header<T, L> {
    unsafe fn destroy(mut pointer: ptr::NonNull<Self>) {
        // SAFETY: no chain or header loan remains after the last edge.
        unsafe {
            let header = pointer.as_mut();
            if header.nodes.available() != header.nodes.capacity().len() {
                header.nodes.drop_values();
            }
            header.rows.drop_values();
            alloc::raw::LayoutExt::deallocate(header.block, pointer);
        }
    }
}

impl<T, L> Header<T, L> {
    pub fn try_new(plan: segments::Plan) -> Result<mem::raw::Owner<Self>, alloc::Error> {
        if plan.chains > plan.segments / 2 {
            return Err(alloc::Overflow.into());
        }
        Self::allocate(Allocation::try_new(plan)?)
    }

    pub fn capacity(&self) -> segments::Plan {
        segments::Plan {
            segments: self.nodes.capacity().len(),
            chains: self.rows.capacity().len(),
        }
    }

    pub fn available(&self) -> segments::Plan {
        segments::Plan {
            segments: self.nodes.available(),
            chains: self.rows.available(),
        }
    }

    pub fn try_hold(&self) -> Result<mem::raw::Owner<Self>, rc::Error> {
        unsafe { mem::raw::Edge::try_retain(self) }?;
        Ok(unsafe { mem::raw::Owner::from_raw(ptr::NonNull::from(self)) })
    }

    pub(super) fn try_reserve(
        current: u32,
        required: NonZero<u32>,
    ) -> Result<mem::raw::Owner<Self>, alloc::Error> {
        let required = required.get() as usize;
        let capacity =
            alloc::raw::Layout::<linked::raw::Node<T>>::reserve(current as usize, required)
                .min(u32::MAX as usize);
        let block = match Allocation::try_new(segments::Plan {
            segments: capacity,
            chains: 1,
        }) {
            Ok(block) => block,
            Err(error) if capacity == required => return Err(error.into()),
            Err(_) => Allocation::try_new(segments::Plan {
                segments: required,
                chains: 1,
            })?,
        };
        Self::allocate(block)
    }

    fn allocate(block: Allocation<T, L>) -> Result<mem::raw::Owner<Self>, alloc::Error> {
        let layout = block.bundle.layout();
        let fields = block.bundle.try_allocate()?;
        let pointer = fields.prior().prior().root();
        // SAFETY: these admitted tails have the exact element types and capacities.
        let header = unsafe {
            Header {
                block: layout,
                refs: mem::raw::Count::one(),
                nodes: block.nodes.bind(fields.prior().tail()),
                rows: block.rows.bind(fields.tail()),
            }
        };
        // SAFETY: the uniquely owned header prefix is aligned and uninitialized.
        unsafe { pointer.write(header) };
        Ok(unsafe { mem::raw::Owner::from_raw(pointer) })
    }
}

impl<'d> Header<super::Run<'d>> {
    /// # Safety
    /// root is the disjoint uninitialized final edge field and key is its EMPTY key.
    pub unsafe fn try_retain<S: hold::raw::Retain<'d> + ?Sized, E>(
        &self,
        view: buffer::View<'_, S>,
        budget: &resident::Budget<'d>,
        choice: bool,
        root: &mut MaybeUninit<mem::raw::Owner<Self>>,
        key: &mut super::Key,
    ) -> Result<(), E>
    where
        E: From<segments::Error> + From<hold::Error>,
    {
        if view.is_empty() {
            return Ok(());
        }
        let node = linked::raw::Vacant::try_new(&self.nodes)
            .ok_or(segments::Error::SegmentCapacity(capacity::Shortage::ONE))?;
        let edge = self.try_hold().map_err(segments::Error::Retain)?;
        let mut owner = MaybeUninit::<storage::Shared<resident::State<'d>>>::uninit();
        if choice {
            S::try_retain(view, budget, &mut owner)?;
        } else {
            S::try_copy(view, budget, &mut owner)?;
        }
        let owner = unsafe { storage::NonEmpty::assume(owner.assume_init()) };
        let index = unsafe { node.insert(owner).into_index() };
        root.write(edge);
        *key = super::Key::single(index);
        Ok(())
    }
}

impl<'d> Header<super::Run<'d>> {
    /// # Safety
    /// root is the disjoint uninitialized final edge field and key is EMPTY.
    pub unsafe fn try_bound<C>(
        &self,
        source: &queue::Slice<'_, C>,
        retain: &hold::Retention<C>,
        policy: hold::Policy,
        root: &mut MaybeUninit<mem::raw::Owner<Self>>,
        key: &mut super::Key,
    ) -> Result<(), queue::RetainError>
    where
        C: buffer::raw::Segment + Into<storage::Shared<resident::State<'d>>>,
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
            linked::raw::Reserve::try_new(&self.nodes, capacity::Count::new(count.into_raw()))
                .map_err(segments::Error::SegmentCapacity)?;
        let row = if count.is_many() {
            Some(
                linked::raw::Vacant::try_new(&self.rows)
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
            let result = if policy.can_share(logical, view.as_inner().source) {
                view.try_retain()
                    .map_err(segments::Error::Retain)
                    .map_err(queue::RetainError::from)
            } else {
                let input = unsafe {
                    buffer::raw::Slices::new(
                        NonZero::new_unchecked(logical.get() as u32),
                        [view.as_inner().as_slice()],
                    )
                };
                retain.try_item(input).map_err(queue::RetainError::Copy)
            };
            let owner = match result {
                Ok(owner) => owner,
                Err(error) => {
                    drop(reserve);
                    drop(unsafe { linked::raw::Drain::new(&self.nodes, links.head_raw()) });
                    return Err(error);
                }
            };
            resident = match total::Error::resident(resident, buffer::Residency::resident(&owner)) {
                Ok(resident) => resident,
                Err(error) => {
                    drop(owner);
                    drop(reserve);
                    drop(unsafe { linked::raw::Drain::new(&self.nodes, links.head_raw()) });
                    return Err(segments::Error::from(error).into());
                }
            };
            let owner = owner.into_storage().into();
            // SAFETY: sealed Segment's Shared conversions preserve these nonempty bytes.
            let owner = unsafe { storage::NonEmpty::assume(owner) };
            let index = unsafe {
                linked::raw::Reserve::claim(depot::raw::Proof::new(&mut reserve), owner)
                    .into_index()
            };
            unsafe { links.append_end(&self.nodes, index) };
        }
        let selected = match row {
            Some(row) => {
                let count = unsafe { NonZero::new_unchecked(count.into_raw()) };
                let totals = super::Totals {
                    logical: (),
                    nodes: count,
                    len: unsafe { NonZero::new_unchecked(source.len()) },
                    resident,
                };
                super::Key::multi(unsafe {
                    row.insert(super::Descriptor { links, totals }).into_index()
                })
            }
            None => super::Key::single(links.head_raw()),
        };
        root.write(edge);
        *key = selected;
        Ok(())
    }
}

struct Allocation<T, L> {
    bundle: alloc::raw::Bundle<
        alloc::raw::Tail<
            alloc::raw::Tail<alloc::raw::Layout<Header<T, L>>, linked::raw::Node<T>>,
            linked::raw::Node<super::Descriptor<L>>,
        >,
    >,
    pub(super) nodes: linked::raw::Capacity<T>,
    pub(super) rows: linked::raw::Capacity<super::Descriptor<L>>,
}

impl<T, L> Allocation<T, L> {
    fn try_new(plan: segments::Plan) -> Result<Self, alloc::Overflow> {
        let nodes = linked::raw::Capacity::new(plan.segments)?;
        let rows = linked::raw::Capacity::new(plan.chains)?;
        let bundle = alloc::raw::Bundle::try_root::<Header<T, L>>(1)?
            .try_tail::<linked::raw::Node<T>>(nodes.len())?
            .try_tail::<linked::raw::Node<super::Descriptor<L>>>(rows.len())?;
        Ok(Self {
            bundle,
            nodes,
            rows,
        })
    }
}

impl<T, L: Copy> Header<T, L> {
    pub(super) unsafe fn totals(&self, key: &super::Occupied) -> super::Totals<L>
    where
        super::Totals<L>: for<'a> From<&'a T>,
    {
        match *key {
            super::Occupied::Single(index) => {
                super::Totals::from(unsafe { self.nodes.value(index) })
            }
            super::Occupied::Multi(index) => unsafe { self.rows.value(index) }.totals,
        }
    }
}
impl<T, L> Header<T, L> {
    pub(super) unsafe fn node_count(&self, key: &super::Key) -> NonZero<u32> {
        match unsafe { key.occupied() } {
            super::Occupied::Single(_) => NonZero::<u32>::MIN,
            super::Occupied::Multi(index) => unsafe { self.rows.value(index) }.totals.nodes,
        }
    }
}
impl<'d> Header<super::Run<'d>> {
    /// # Safety
    /// key is an unchanged live partition in this root.
    pub unsafe fn len(&self, key: &super::Key) -> usize {
        match key.state() {
            None => 0,
            Some(super::Occupied::Single(index)) => unsafe { self.nodes.value(index) }.len().get(),
            Some(super::Occupied::Multi(index)) => {
                unsafe { self.rows.value(index) }.totals.len.get()
            }
        }
    }

    /// # Safety
    /// key is an unchanged live partition in this root.
    pub unsafe fn count(&self, key: &super::Key) -> segments::Count {
        match key.state() {
            None => segments::Count::EMPTY,
            Some(super::Occupied::Single(_)) => segments::Count::ONE,
            Some(super::Occupied::Multi(index)) => {
                segments::Count::new(unsafe { self.rows.value(index) }.totals.nodes.get())
            }
        }
    }

    /// # Safety
    /// key is an unchanged live partition in this root for the returned borrow.
    pub unsafe fn contiguous<'a>(&'a self, key: &'a super::Key) -> Option<&'a [u8]> {
        match key.state() {
            None => Some(&[]),
            Some(super::Occupied::Single(index)) => {
                Some(unsafe { self.nodes.value(index) }.as_ref())
            }
            Some(super::Occupied::Multi(_)) => None,
        }
    }
}

impl<T, L> Header<T, L> {
    /// # Safety
    /// key is the unchanged sole partition in this original root.
    pub unsafe fn usage(&self, key: &super::Key) -> segments::Plan {
        match key.state() {
            None => segments::Plan {
                segments: 0,
                chains: 0,
            },
            Some(super::Occupied::Single(_)) => segments::Plan {
                segments: 1,
                chains: 0,
            },
            Some(super::Occupied::Multi(index)) => segments::Plan {
                segments: unsafe { self.rows.value(index) }.totals.nodes.get() as usize,
                chains: 1,
            },
        }
    }
}

impl<'d> Header<super::Run<'d>> {
    /// # Safety
    /// key owns an unchanged live partition in self for the returned borrow.
    pub unsafe fn runs<'a>(
        &'a self,
        key: &'a super::Key,
    ) -> (usize, linked::Iter<'a, super::Run<'d>>) {
        let (len, first) = match key.state() {
            None => (0, linked::raw::Index::NONE),
            Some(super::Occupied::Single(index)) => {
                (unsafe { self.nodes.value(index) }.len().get(), index)
            }
            Some(super::Occupied::Multi(index)) => {
                let row = unsafe { self.rows.value(index) };
                (row.totals.len.get(), row.links.head_raw())
            }
        };
        (len, unsafe { linked::Iter::new(&self.nodes, first) })
    }
}

impl<T, L> Header<T, L> {
    pub(super) unsafe fn publish(
        &self,
        links: ends::Exclusive<linked::raw::Index>,
        totals: super::Totals<L>,
        row: Option<linked::raw::Index>,
    ) -> super::Key {
        if totals.nodes.get() == 1 {
            super::Key::single(links.head_raw())
        } else {
            let value = super::Descriptor { links, totals };
            let index = match row {
                Some(index) => {
                    unsafe { *self.rows.value_ptr(index) = value };
                    index
                }
                None => unsafe { linked::raw::Vacant::insert_one(&self.rows, value).into_index() },
            };
            super::Key::multi(index)
        }
    }
}
