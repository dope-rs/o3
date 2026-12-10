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
    pub(super) fn admit(&self, nodes: capacity::Count, new_row: bool) -> Result<(), Space> {
        self.nodes.check(nodes).map_err(Space::Nodes)?;
        if new_row {
            self.rows
                .check(capacity::Count::new(1))
                .map_err(Space::Descriptors)?;
        }
        Ok(())
    }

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
    /// The destination is empty.
    pub unsafe fn try_retain<S: hold::raw::Retain<'d> + ?Sized, E>(
        &self,
        view: buffer::View<'_, S>,
        budget: &resident::Budget<'d>,
        choice: bool,
        target: &mut super::Retained<'d>,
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
        let owner = unsafe { storage::raw::present(owner.assume_init()) };
        let index = unsafe { node.insert(owner).into_index() };
        target.root.write(edge);
        target.key = super::Key::single(index);
        Ok(())
    }

    /// # Safety
    /// The destination is empty.
    pub unsafe fn try_bound<C>(
        &self,
        source: &queue::Slice<'_, C>,
        retain: &hold::Retention<C>,
        policy: hold::Policy,
        target: &mut super::Retained<'d>,
    ) -> Result<(), queue::RetainError>
    where
        C: buffer::raw::Segment + Into<storage::Shared<resident::State<'d>>>,
    {
        let Some(len) = NonZero::new(source.len()) else {
            return Ok(());
        };
        let mut parts = source.fragments();
        // SAFETY: this cursor covers exactly the admitted nonempty source slice.
        let (mut view, count) = unsafe { queue::raw::first_and_count(&mut parts, len) };
        let mut reserve =
            linked::raw::Reserve::try_new(&self.nodes, capacity::Count::new(count.get()))
                .map_err(segments::Error::SegmentCapacity)?;
        let row = if count.get() > 1 {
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
        loop {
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
            let owner = match result.and_then(|owner| {
                resident = total::Error::resident(resident, buffer::Residency::resident(&owner))
                    .map_err(segments::Error::from)?;
                Ok(owner)
            }) {
                Ok(owner) => owner,
                Err(error) => {
                    drop(reserve);
                    drop(unsafe { linked::raw::Drain::new(&self.nodes, links.head_raw()) });
                    return Err(error);
                }
            };
            let owner = owner.into_storage().into();
            // SAFETY: sealed Segment's Shared conversions preserve these nonempty bytes.
            let owner = unsafe { storage::raw::present(owner) };
            let index = unsafe {
                linked::raw::Reserve::claim(depot::raw::Proof::new(&mut reserve), owner)
                    .into_index()
            };
            unsafe { links.append_end(&self.nodes, index) };
            let Some(next) = queue::raw::next_view(&mut parts) else {
                break;
            };
            view = next;
        }
        let selected = match row {
            Some(row) => {
                let totals = super::Totals {
                    logical: (),
                    nodes: count,
                    len,
                    resident,
                };
                super::Key::multi(unsafe {
                    row.insert(super::Descriptor { links, totals }).into_index()
                })
            }
            None => super::Key::single(links.head_raw()),
        };
        target.root.write(edge);
        target.key = selected;
        Ok(())
    }
}

type Fields<T, L> = alloc::raw::Tail<
    alloc::raw::Tail<alloc::raw::Layout<Header<T, L>>, linked::raw::Node<T>>,
    linked::raw::Node<super::Descriptor<L>>,
>;

struct Allocation<T, L> {
    bundle: alloc::raw::Bundle<Fields<T, L>>,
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
impl Header<super::Run<'_>> {
    /// # Safety
    /// key is an unchanged live partition in this root.
    pub unsafe fn len(&self, key: &super::Key) -> usize {
        key.state().map_or(0, |key| unsafe { key.len(self) }.get())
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
    /// The links own at least two live nodes in this root. The descriptor
    /// slot is either the retained row or an admitted vacancy.
    pub(super) unsafe fn publish(
        &self,
        links: ends::Exclusive<linked::raw::Index>,
        totals: super::Totals<L>,
        row: Option<linked::raw::Index>,
    ) -> super::Key {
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
