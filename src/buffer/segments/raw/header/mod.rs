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
    mem::{self, credit, rc},
};
use std::{alloc::Layout, num::NonZero, ptr};

mod totals;
pub(in crate::buffer::segments::raw) use totals::{
    Descriptor, Logical, Measure, Suffix, Total, Totals,
};

pub(in crate::buffer::segments) enum Space {
    Nodes(credit::Error),
    Descriptors(credit::Error),
}

impl Space {
    pub(in crate::buffer::segments::raw) fn reserve<T, L>(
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
    pub(in crate::buffer::segments::raw) nodes: linked::raw::Store<T>,
    pub(in crate::buffer::segments::raw) rows: linked::raw::Store<super::Descriptor<L>>,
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
            alloc::raw::Layout::deallocate(header.block, pointer);
        }
    }
}

impl<T, L> Header<T, L> {
    pub(in crate::buffer::segments::raw) fn admit(
        &self,
        nodes: capacity::Count,
        new_row: bool,
    ) -> Result<(), Space> {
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
        let root = self
            .nodes
            .pointer()
            .cast::<Self>()
            .with_addr(ptr::NonNull::from(self).addr());
        Ok(unsafe { mem::raw::Owner::from_raw(root) })
    }

    pub(in crate::buffer::segments::raw) fn try_reserve(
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
                nodes: linked::raw::Store::bind(block.nodes, fields.prior().tail()),
                rows: linked::raw::Store::bind(block.rows, fields.tail()),
            }
        };
        // SAFETY: the uniquely owned header prefix is aligned and uninitialized.
        unsafe { pointer.write(header) };
        Ok(unsafe { mem::raw::Owner::from_raw(pointer) })
    }
}

pub(super) trait Published {
    const ROW: bool;
}

impl Published for super::Run<'_> {
    const ROW: bool = false;
}

impl<L> Published for Descriptor<L> {
    const ROW: bool = true;
}

struct Ready<'a, 'd, T>(
    mem::raw::Owner<super::Plain<'d>>,
    linked::raw::Live<T, &'a linked::raw::Store<T>>,
);

impl<'d, T: Published> Ready<'_, 'd, T> {
    fn finish(self) -> super::Retained<'d> {
        super::Retained::held(self.0, unsafe { super::Live::slot(self.1) })
    }
}

pub(in crate::buffer::segments::raw) enum Row<'a, L> {
    Held(linked::raw::Live<super::Descriptor<L>, &'a linked::raw::Store<super::Descriptor<L>>>),
    Vacant(linked::raw::Vacant<super::Descriptor<L>, &'a linked::raw::Store<super::Descriptor<L>>>),
}

impl<'a, L> Row<'a, L> {
    pub(in crate::buffer::segments::raw) unsafe fn publish(
        self,
        value: super::Descriptor<L>,
    ) -> linked::raw::Live<super::Descriptor<L>, &'a linked::raw::Store<super::Descriptor<L>>> {
        match self {
            Self::Held(mut row) => {
                *row.get_mut() = value;
                row
            }
            Self::Vacant(row) => row.insert(value),
        }
    }
}

impl<'d> Header<super::Run<'d>> {
    pub fn try_retain<S: hold::raw::Retain<'d> + ?Sized, E>(
        &self,
        view: buffer::View<'_, S>,
        budget: resident::Budget<'d, S::Payer>,
        policy: hold::Policy,
    ) -> Result<super::Retained<'d>, E>
    where
        E: From<segments::Error> + From<hold::Error>,
    {
        let Ok(view) = storage::NonEmpty::try_new(view) else {
            return Ok(super::Retained::new());
        };
        let choice = policy.can_share(view.len(), view.as_inner().source());
        let node = linked::raw::Vacant::try_new(&self.nodes)
            .ok_or(segments::Error::SegmentCap(credit::Error::ONE))?;
        let edge = self.try_hold().map_err(segments::Error::Retain)?;
        let owner = view.try_hold(budget, choice)?;
        Ok(Ready(edge, node.insert(owner)).finish())
    }

    pub fn try_bound<C>(
        &self,
        source: &queue::Slice<'_, C>,
        retain: &hold::Retention<C>,
        policy: hold::Policy,
    ) -> Result<super::Retained<'d>, queue::RetainError>
    where
        C: buffer::raw::Retained + Into<storage::Shared<resident::State<'d>>>,
    {
        let mut parts = source.fragments();
        let Some((mut view, count, len)) = parts.front() else {
            return Ok(super::Retained::new());
        };
        let mut reserve =
            linked::raw::Reserve::try_new(&self.nodes, capacity::Count::new(count.get()))
                .map_err(segments::Error::SegmentCap)?;
        let row = if count.get() > 1 {
            Some(
                linked::raw::Vacant::try_new(&self.rows)
                    .ok_or(segments::Error::ChainCap(credit::Error::ONE))?,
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
                    drop(super::Detached(&self.nodes, links.head_raw()).drain());
                    return Err(error);
                }
            };
            let owner = owner.into_run();
            let node = unsafe {
                linked::raw::Reserve::claim(depot::raw::Proof::available(&mut reserve), owner)
            };
            unsafe { linked::raw::Live::append_ends(depot::raw::Proof::append(node, &mut links)) };
            let Some(next) = parts.next_view() else {
                break;
            };
            view = next;
        }
        Ok(match row {
            Some(row) => {
                let totals = super::Totals {
                    logical: (),
                    nodes: count,
                    len,
                    resident,
                };
                Ready(edge, row.insert(super::Descriptor { links, totals })).finish()
            }
            None => super::Retained::held(edge, unsafe { super::Live::sole(links) }),
        })
    }
}

type Fields<T, L> = alloc::raw::Tail<
    alloc::raw::Tail<alloc::raw::Layout<Header<T, L>>, linked::raw::Node<T>>,
    linked::raw::Node<super::Descriptor<L>>,
>;

struct Allocation<T, L> {
    bundle: alloc::raw::Bundle<Fields<T, L>>,
    pub(in crate::buffer::segments::raw) nodes: linked::raw::Capacity<T>,
    pub(in crate::buffer::segments::raw) rows: linked::raw::Capacity<super::Descriptor<L>>,
}

impl<T, L> Allocation<T, L> {
    fn try_new(plan: segments::Plan) -> Result<Self, alloc::Overflow> {
        let nodes = linked::raw::Capacity::new(plan.segments)?;
        let rows = linked::raw::Capacity::new(plan.chains)?;
        let bundle = alloc::raw::Bundle::root::<Header<T, L>>()
            .try_tail::<linked::raw::Node<T>>(nodes.len())?
            .try_tail::<linked::raw::Node<super::Descriptor<L>>>(rows.len())?;
        Ok(Self {
            bundle,
            nodes,
            rows,
        })
    }
}
