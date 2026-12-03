use crate::{
    alloc, base,
    buffer::{
        self, hold,
        hold::Charge,
        resident,
        segments::{self, Count, assembly, assembly::total, queue, ranges, scatter},
        storage,
        storage::NonEmpty,
        write::consume,
    },
    depot::{self, arena::linked, arena::linked::fifo::ends, capacity},
    mem::{self, Rejected, rc, slot},
};
use std::{
    alloc::Layout,
    convert::Infallible,
    iter,
    mem::{ManuallyDrop, MaybeUninit, forget, replace, swap, take},
    num::NonZero,
    ops::{self, ControlFlow},
    ptr,
};

/// Portable tagged index for Empty, Single, and Multi states.
#[derive(Debug)]
#[repr(transparent)]
pub struct Key(usize);

/// A decoded key whose retained owner is known to be nonempty.
enum Occupied {
    Single(linked::raw::Index),
    Multi(linked::raw::Index),
}

impl Key {
    const MULTI: usize = 1usize << (usize::BITS - 1);

    pub const EMPTY: Self = Self(0);

    pub const fn is_empty(&self) -> bool {
        self.0 == 0
    }

    const fn state(&self) -> Option<Occupied> {
        if self.0 == 0 {
            return None;
        }
        // SAFETY: the empty key was excluded above.
        Some(unsafe { self.occupied() })
    }

    /// # Safety
    /// This key retains a live single node or multi row, never Empty.
    const unsafe fn occupied(&self) -> Occupied {
        let index = linked::raw::Index::new(((self.0 & !Self::MULTI) - 1) as u32);
        if self.0 & Self::MULTI == 0 {
            Occupied::Single(index)
        } else {
            Occupied::Multi(index)
        }
    }

    fn single(index: linked::raw::Index) -> Self {
        let value = index.raw() as usize + 1;
        Self(value)
    }

    fn multi(index: linked::raw::Index) -> Self {
        let value = index.raw() as usize + 1;
        Self(Self::MULTI | value)
    }

    /// # Safety
    /// This key is in the multi state.
    const unsafe fn multi_index(&self) -> linked::raw::Index {
        linked::raw::Index::new(((self.0 & !Self::MULTI) - 1) as u32)
    }
}

#[derive(Debug)]
pub struct Data<'d, Inline: Copy = (), Ranges: Copy = ()> {
    state: State<'d, Inline, Ranges>,
}

#[derive(Debug)]
enum State<'d, Inline: Copy, Ranges: Copy> {
    Contiguous {
        owner: storage::NonEmpty<storage::Shared<resident::State<'d>>>,
        inline: Inline,
    },
    Ranges {
        owner: ranges::raw::Owned<'d>,
        ranges: Ranges,
    },
    Plain {
        root: mem::raw::Owner<Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>>,
        key: Key,
    },
    Ranged {
        root: mem::raw::Owner<Header<Part<'d>, NonZero<u32>>>,
        key: Key,
        ranges: Ranges,
    },
}

impl<I: Copy, R: Copy> Drop for Data<'_, I, R> {
    fn drop(&mut self) {
        match &self.state {
            State::Contiguous { .. } | State::Ranges { .. } => {}
            State::Plain { root, key } => unsafe { key.clear(root.get()) },
            State::Ranged { root, key, .. } => unsafe { key.clear(root.get()) },
        }
    }
}

#[derive(Debug)]
pub enum Part<'d, R: Copy = ()> {
    Contiguous(storage::NonEmpty<storage::Shared<resident::State<'d>>>),
    Ranges(ranges::raw::Owned<'d>, R),
}

impl<'d> From<storage::NonEmpty<storage::Shared<resident::State<'d>>>> for Part<'d> {
    fn from(owner: storage::NonEmpty<storage::Shared<resident::State<'d>>>) -> Self {
        Self::Contiguous(owner)
    }
}

impl<'d, R: Copy> Part<'d, R> {
    fn count(&self) -> NonZero<u32> {
        match self {
            Self::Contiguous(_) => NonZero::<u32>::MIN,
            Self::Ranges(owner, _) => owner.count(),
        }
    }

    fn len(&self) -> NonZero<usize> {
        match self {
            Self::Contiguous(owner) => owner.len(),
            Self::Ranges(owner, _) => owner.len,
        }
    }

    fn resident(&self) -> usize {
        match self {
            Self::Contiguous(owner) => buffer::Residency::resident(owner),
            Self::Ranges(owner, _) => owner.resident(),
        }
    }

    fn first(&self) -> &[u8] {
        match self {
            Self::Contiguous(owner) => owner.as_ref(),
            Self::Ranges(owner, _) => owner.first(),
        }
    }
}

impl<'d, R: Copy> From<Part<'d, R>> for Data<'d, (), R> {
    fn from(part: Part<'d, R>) -> Self {
        Self {
            state: match part {
                Part::Contiguous(owner) => State::Contiguous { owner, inline: () },
                Part::Ranges(owner, ranges) => State::Ranges { owner, ranges },
            },
        }
    }
}

impl<'a, 'd: 'a, I: Copy + 'a, R: Copy + 'a> From<slot::Occupied<'a, Option<Data<'d, I, R>>>>
    for Option<Data<'d, I, R>>
{
    fn from(owner: slot::Occupied<'a, Self>) -> Self {
        owner.into_inner()
    }
}

impl<'d, R: Copy> Data<'d, (), R> {
    pub fn new(owner: storage::Shared<resident::State<'d>>) -> Option<Self> {
        storage::NonEmpty::try_new(owner).ok().map(Self::from)
    }
}

impl<'d, R: Copy> From<storage::NonEmpty<storage::Shared<resident::State<'d>>>>
    for Data<'d, (), R>
{
    fn from(owner: storage::NonEmpty<storage::Shared<resident::State<'d>>>) -> Self {
        Self {
            state: State::Contiguous { owner, inline: () },
        }
    }
}

impl<'d, I: Copy, R: Copy> Data<'d, I, R> {
    pub fn into_inline(self) -> Data<'d, (), R> {
        let source = ManuallyDrop::new(self);
        Data {
            state: match unsafe { ptr::read(&source.state) } {
                State::Contiguous { owner, .. } => State::Contiguous { owner, inline: () },
                State::Ranges { owner, ranges } => State::Ranges { owner, ranges },
                State::Plain { root, key } => State::Plain { root, key },
                State::Ranged { root, key, ranges } => State::Ranged { root, key, ranges },
            },
        }
    }
}

impl<'d> From<Data<'d, (), Infallible>> for Data<'d> {
    fn from(source: Data<'d, (), Infallible>) -> Self {
        let source = ManuallyDrop::new(source);
        Self {
            state: match unsafe { ptr::read(&source.state) } {
                State::Contiguous { owner, inline: () } => State::Contiguous { owner, inline: () },
                State::Plain { root, key } => State::Plain { root, key },
                State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match ranges {},
            },
        }
    }
}

impl<'d> From<ranges::raw::Owned<'d>> for Data<'d> {
    fn from(owner: ranges::raw::Owned<'d>) -> Self {
        Self {
            state: State::Ranges { owner, ranges: () },
        }
    }
}

#[derive(Debug)]
pub struct Header<T, L = ()> {
    block: Layout,
    refs: mem::raw::Count,
    nodes: linked::raw::Store<T>,
    rows: linked::raw::Store<Descriptor<L>>,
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

    fn try_reserve(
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

impl<'d> Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>> {
    /// # Safety
    /// root is the disjoint uninitialized final edge field and key is its EMPTY key.
    pub unsafe fn try_retain<S: hold::raw::Retain<'d> + ?Sized, E>(
        &self,
        view: buffer::View<'_, S>,
        budget: &resident::Budget<'d>,
        choice: bool,
        root: &mut MaybeUninit<mem::raw::Owner<Self>>,
        key: &mut Key,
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
        *key = Key::single(index);
        Ok(())
    }
}

impl<'d> Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>> {
    /// # Safety
    /// root is the disjoint uninitialized final edge field and key is EMPTY.
    pub unsafe fn try_bound<C>(
        &self,
        source: &queue::Slice<'_, C>,
        retain: &hold::Retention<C>,
        policy: hold::Policy,
        root: &mut MaybeUninit<mem::raw::Owner<Self>>,
        key: &mut Key,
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
                let totals = Totals {
                    logical: (),
                    nodes: count,
                    len: unsafe { NonZero::new_unchecked(source.len()) },
                    resident,
                };
                Key::multi(unsafe { row.insert(Descriptor { links, totals }).into_index() })
            }
            None => Key::single(links.head_raw()),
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
            linked::raw::Node<Descriptor<L>>,
        >,
    >,
    nodes: linked::raw::Capacity<T>,
    rows: linked::raw::Capacity<Descriptor<L>>,
}

impl<T, L> Allocation<T, L> {
    fn try_new(plan: segments::Plan) -> Result<Self, alloc::Overflow> {
        let nodes = linked::raw::Capacity::new(plan.segments)?;
        let rows = linked::raw::Capacity::new(plan.chains)?;
        let bundle = alloc::raw::Bundle::try_root::<Header<T, L>>(1)?
            .try_tail::<linked::raw::Node<T>>(nodes.len())?
            .try_tail::<linked::raw::Node<Descriptor<L>>>(rows.len())?;
        Ok(Self {
            bundle,
            nodes,
            rows,
        })
    }
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
struct Totals<L = ()> {
    nodes: NonZero<u32>,
    logical: L,
    len: NonZero<usize>,
    resident: usize,
}

impl Totals<NonZero<u32>> {
    fn part(part: &Part<'_>) -> Self {
        Self {
            logical: part.count(),
            nodes: NonZero::<u32>::MIN,
            len: part.len(),
            resident: part.resident(),
        }
    }

    fn try_join(self, added: Self) -> Result<Self, total::Error> {
        let logical = self
            .logical
            .checked_add(added.logical.get())
            .ok_or_else(|| {
                total::Error::Count(assembly::Overflow {
                    current: segments::Count::new(self.logical.get()),
                    added: segments::Count::new(added.logical.get()),
                })
            })?;
        let len = self
            .len
            .checked_add(added.len.get())
            .ok_or(total::Error::Logical(assembly::Overflow {
                current: self.len.get(),
                added: added.len.get(),
            }))?;
        let resident = total::Error::resident(self.resident, added.resident)?;
        // SAFETY: each node owns at least one logical range. The checked logical
        // sum therefore bounds this positive physical sum without another check.
        let nodes = unsafe { NonZero::new_unchecked(self.nodes.get() + added.nodes.get()) };
        Ok(Self {
            nodes,
            logical,
            len,
            resident,
        })
    }
}

impl From<Totals<()>> for Totals<NonZero<u32>> {
    fn from(totals: Totals<()>) -> Self {
        Self {
            nodes: totals.nodes,
            logical: totals.nodes,
            len: totals.len,
            resident: totals.resident,
        }
    }
}

#[derive(Debug)]
struct Descriptor<L = ()> {
    links: ends::Exclusive<linked::raw::Index>,
    totals: Totals<L>,
}

impl<L> Descriptor<L> {
    /// # Safety
    /// next is this original partition's first rest node, followed by a
    /// live tail. len and resident are the removed head's admitted totals.
    unsafe fn remove_front(&mut self, next: linked::raw::Index, len: usize, resident: usize) {
        self.totals.nodes = segments::Plural(self.totals.nodes).tail();
        self.totals.len = unsafe { NonZero::new_unchecked(self.totals.len.get() - len) };
        self.totals.resident -= resident;
        self.links = unsafe { ends::Exclusive::from_ends(next, self.links.tail_raw()) };
    }
}

pub(super) enum Space {
    Nodes(capacity::Shortage),
    Descriptors(capacity::Shortage),
}

unsafe fn publish_key<T, L>(
    root: &Header<T, L>,
    links: ends::Exclusive<linked::raw::Index>,
    totals: Totals<L>,
    row: Option<linked::raw::Index>,
) -> Key {
    if totals.nodes.get() == 1 {
        Key::single(links.head_raw())
    } else {
        let value = Descriptor { links, totals };
        let index = match row {
            Some(index) => {
                unsafe { *root.rows.value_ptr(index) = value };
                index
            }
            None => unsafe { linked::raw::Vacant::insert_one(&root.rows, value).into_index() },
        };
        Key::multi(index)
    }
}

struct Selection<'d> {
    first: linked::raw::Index,
    last: linked::raw::Index,
    next: linked::raw::Index,
    taken: u32,
    prefix: Totals,
    rest: NonZero<u32>,
    edge_mem: usize,
    boundary: Option<Boundary<'d>>,
}

struct Boundary<'d> {
    source: *mut storage::NonEmpty<storage::Shared<resident::State<'d>>>,
    amount: NonZero<usize>,
}

impl Boundary<'_> {
    /// # Safety
    /// This is the original owner's unchanged strict prefix under its exclusive loan.
    unsafe fn discard(self) {
        unsafe { (&mut *self.source).consume(self.amount) };
    }
}

pub struct Cut<'a, 'd, const N: usize> {
    source: &'a mut Data<'d, (), Infallible>,
    charge: [Charge; N],
    detail: Detail<'d>,
}

union Detail<'d> {
    contiguous: NonZero<usize>,
    plain: ManuallyDrop<Selection<'d>>,
}

impl Totals<()> {
    fn try_join(self, added: Self) -> Result<Self, total::Error> {
        let nodes = self
            .nodes
            .checked_add(added.nodes.get())
            .ok_or(total::Error::Count(assembly::Overflow {
                current: segments::Count::new(self.nodes.get()),
                added: segments::Count::new(added.nodes.get()),
            }))?;
        let len = self
            .len
            .checked_add(added.len.get())
            .ok_or(total::Error::Logical(assembly::Overflow {
                current: self.len.get(),
                added: added.len.get(),
            }))?;
        let resident = total::Error::resident(self.resident, added.resident)?;
        Ok(Self {
            nodes,
            logical: (),
            len,
            resident,
        })
    }
}

impl<'d> Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>> {
    unsafe fn totals(&self, key: &Occupied) -> Totals<()> {
        match *key {
            Occupied::Single(index) => {
                let owner = unsafe { self.nodes.value(index) };
                Totals {
                    nodes: NonZero::<u32>::MIN,
                    logical: (),
                    len: owner.len(),
                    resident: buffer::Residency::resident(owner),
                }
            }
            Occupied::Multi(index) => unsafe { self.rows.value(index) }.totals,
        }
    }
}

impl Header<Part<'_>, NonZero<u32>> {
    unsafe fn totals(&self, key: &Occupied) -> Totals<NonZero<u32>> {
        match *key {
            Occupied::Single(index) => Totals::part(unsafe { self.nodes.value(index) }),
            Occupied::Multi(index) => unsafe { self.rows.value(index) }.totals,
        }
    }
}

fn admit<T, L, const N: usize>(
    root: &Header<T, L>,
    nodes: [capacity::Count; N],
    row: Option<linked::raw::Index>,
    total: NonZero<u32>,
) -> Result<(), Space> {
    if const { N != 0 } {
        root.nodes.check(nodes[0]).map_err(Space::Nodes)?;
    }
    if total.get() > 1 && row.is_none() {
        root.rows
            .check(capacity::Count::new(1))
            .map_err(Space::Descriptors)?;
    }
    Ok(())
}

unsafe fn transfer<S, T: From<S>, L, K, const N: usize>(
    output: &Header<T, K>,
    input: &Header<S, L>,
    original: &Occupied,
    count: [capacity::Count; N],
    row: Option<linked::raw::Index>,
) -> ends::Exclusive<linked::raw::Index> {
    let (links, old_row) = match original {
        Occupied::Single(index) => (unsafe { ends::Exclusive::from_ends(*index, *index) }, None),
        Occupied::Multi(index) => (
            unsafe { ptr::read(&input.rows.value(*index).links) },
            Some(*index),
        ),
    };
    let links = if const { N == 0 } {
        links
    } else {
        unsafe { linked::raw::Reserve::new(&output.nodes, count[0]).move_from(&input.nodes, links) }
    };
    if let Some(index) = old_row
        && (N != 0 || row != Some(index))
    {
        drop(unsafe { linked::raw::Live::detached(&input.rows, index) });
    }
    links
}

unsafe fn append_links<T, L, const FRONT: bool>(
    root: &Header<T, L>,
    target: &mut Key,
    old: Option<&Occupied>,
    incoming: ends::Exclusive<linked::raw::Index>,
    total: Totals<L>,
    row: Option<linked::raw::Index>,
) {
    let links = match old {
        None => incoming,
        Some(old) => {
            let prior = match old {
                Occupied::Single(index) => unsafe { ends::Exclusive::from_ends(*index, *index) },
                Occupied::Multi(index) => unsafe { ptr::read(&root.rows.value(*index).links) },
            };
            let (mut first, last) = if FRONT {
                (incoming, prior)
            } else {
                (prior, incoming)
            };
            unsafe { first.append_chain(&root.nodes, last) };
            first
        }
    };
    *target = unsafe { publish_key(root, links, total, row) };
}

/// # Safety
/// N is zero for an already shared root, or one for a distinct input and node count.
/// EDGE is zero for a retained root or one for its empty root field; keys are sole and disjoint.
unsafe fn append<T, L: Copy, const N: usize, const EDGE: usize>(
    output: &Header<T, L>,
    target: &mut Key,
    left: Option<Occupied>,
    right: Occupied,
    origin: [(&Header<T, L>, capacity::Count); N],
    slot: [&mut MaybeUninit<mem::raw::Owner<Header<T, L>>>; EDGE],
    total: Totals<L>,
) -> Result<(), segments::Error> {
    let row = match &left {
        Some(Occupied::Multi(index)) => Some(*index),
        _ => match &right {
            Occupied::Multi(index) if N == 0 => Some(*index),
            _ => None,
        },
    };
    if const { N == 0 } {
        admit::<_, _, 0>(output, [], row, total.nodes)?;
    } else {
        admit::<_, _, 1>(output, [origin[0].1], row, total.nodes)?;
    }
    if const { EDGE != 0 } {
        slot[0].write(output.try_hold().map_err(segments::Error::Retain)?);
    }
    let incoming = if const { N == 0 } {
        unsafe { transfer::<_, _, _, _, 0>(output, output, &right, [], row) }
    } else {
        unsafe { transfer::<_, _, _, _, 1>(output, origin[0].0, &right, [origin[0].1], row) }
    };
    unsafe { append_links::<_, _, false>(output, target, left.as_ref(), incoming, total, row) };
    Ok(())
}

unsafe fn try_existing<S, T: From<S>, L, K, const N: usize, const FRONT: bool>(
    output: &Header<T, K>,
    target: &mut Key,
    origin: &mut mem::raw::Owner<Header<S, L>>,
    left: &Occupied,
    right: &Occupied,
    nodes: [capacity::Count; N],
    total: Totals<K>,
) -> Result<(), Space> {
    let row = match left {
        Occupied::Multi(index) => Some(*index),
        _ => match right {
            Occupied::Multi(index) if N == 0 => Some(*index),
            _ => None,
        },
    };
    admit(output, nodes, row, total.nodes)?;
    let incoming = unsafe { transfer::<_, _, _, _, N>(output, origin.get(), right, nodes, row) };
    drop(unsafe { ptr::read(origin) });
    unsafe { append_links::<_, _, FRONT>(output, target, Some(left), incoming, total, row) };
    Ok(())
}

unsafe fn grow_fresh<S, T: From<S>, L, K, const FRONT: bool>(
    root: &mut mem::raw::Owner<Header<T, K>>,
    target: &mut Key,
    origin: &mut mem::raw::Owner<Header<S, L>>,
    left: &Occupied,
    right: &Occupied,
    counts: (NonZero<u32>, NonZero<u32>),
    total: Totals<K>,
    rejected: Space,
) -> Result<(), assembly::Error> {
    let current = if FRONT { counts.1 } else { counts.0 };
    let fresh = match Header::<T, K>::try_reserve(current.get(), total.nodes) {
        Ok(fresh) => fresh,
        Err(block) => {
            return Err(match rejected {
                Space::Nodes(shortage) => assembly::Error::Nodes {
                    shortage,
                    allocation: block,
                },
                Space::Descriptors(shortage) => assembly::Error::Descriptors {
                    shortage,
                    allocation: block,
                },
            });
        }
    };
    let output = unsafe { &*ptr::from_ref(fresh.get()) };
    let (mut first, last) = if FRONT {
        let first = unsafe {
            transfer::<_, _, _, _, 1>(
                output,
                origin.get(),
                right,
                [capacity::Count::new(counts.1.get())],
                None,
            )
        };
        drop(unsafe { ptr::read(origin) });
        let last = unsafe {
            transfer::<T, T, K, K, 1>(
                output,
                root.get(),
                left,
                [capacity::Count::new(counts.0.get())],
                None,
            )
        };
        drop(unsafe { ptr::read(root) });
        (first, last)
    } else {
        let first = unsafe {
            transfer::<T, T, K, K, 1>(
                output,
                root.get(),
                left,
                [capacity::Count::new(counts.0.get())],
                None,
            )
        };
        drop(unsafe { ptr::read(root) });
        let last = unsafe {
            transfer::<_, _, _, _, 1>(
                output,
                origin.get(),
                right,
                [capacity::Count::new(counts.1.get())],
                None,
            )
        };
        drop(unsafe { ptr::read(origin) });
        (first, last)
    };
    unsafe { first.append_chain(&output.nodes, last) };
    *target = unsafe { publish_key(output, first, total, None) };
    unsafe { ptr::write(root, fresh) };
    Ok(())
}

unsafe fn grow_pair<T, L: Copy>(
    lroot: &mut mem::raw::Owner<Header<T, L>>,
    left_key: &mut Key,
    rroot: &mut mem::raw::Owner<Header<T, L>>,
    rightkey: &mut Key,
    left: Occupied,
    right: Occupied,
    counts: (NonZero<u32>, NonZero<u32>),
    total: Totals<L>,
) -> Result<(), assembly::Error> {
    let leftptr = ptr::from_ref(lroot.get());
    let rightptr = ptr::from_ref(rroot.get());
    let rejected;
    if ptr::eq(leftptr, rightptr) {
        match unsafe {
            try_existing::<_, _, _, _, 0, false>(
                &*leftptr,
                left_key,
                rroot,
                &left,
                &right,
                [],
                total,
            )
        } {
            Ok(()) => return Ok(()),
            Err(error) => rejected = error,
        }
    } else if counts.0 < counts.1 {
        match unsafe {
            try_existing::<_, _, _, _, 1, true>(
                &*rightptr,
                rightkey,
                lroot,
                &right,
                &left,
                [capacity::Count::new(counts.0.get())],
                total,
            )
        } {
            Ok(()) => {
                unsafe { ptr::write(lroot, ptr::read(rroot)) };
                *left_key = unsafe { ptr::read(rightkey) };
                return Ok(());
            }
            Err(_) => {}
        }
        match unsafe {
            try_existing::<_, _, _, _, 1, false>(
                &*leftptr,
                left_key,
                rroot,
                &left,
                &right,
                [capacity::Count::new(counts.1.get())],
                total,
            )
        } {
            Ok(()) => return Ok(()),
            Err(error) => rejected = error,
        }
    } else {
        match unsafe {
            try_existing::<_, _, _, _, 1, false>(
                &*leftptr,
                left_key,
                rroot,
                &left,
                &right,
                [capacity::Count::new(counts.1.get())],
                total,
            )
        } {
            Ok(()) => return Ok(()),
            Err(_) => {}
        }
        match unsafe {
            try_existing::<_, _, _, _, 1, true>(
                &*rightptr,
                rightkey,
                lroot,
                &right,
                &left,
                [capacity::Count::new(counts.0.get())],
                total,
            )
        } {
            Ok(()) => {
                unsafe { ptr::write(lroot, ptr::read(rroot)) };
                *left_key = unsafe { ptr::read(rightkey) };
                return Ok(());
            }
            Err(error) => rejected = error,
        }
    }
    unsafe {
        grow_fresh::<_, _, _, _, false>(
            lroot, left_key, rroot, &left, &right, counts, total, rejected,
        )
    }
}

unsafe fn grow_converted<'d, const FRONT: bool>(
    root: &mut mem::raw::Owner<Header<Part<'d>, NonZero<u32>>>,
    target: &mut Key,
    origin: &mut mem::raw::Owner<Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>>,
    left: Occupied,
    right: Occupied,
    counts: (NonZero<u32>, NonZero<u32>),
    total: Totals<NonZero<u32>>,
) -> Result<(), assembly::Error> {
    let output = unsafe { &*ptr::from_ref(root.get()) };
    let rejected = match unsafe {
        try_existing::<_, _, _, _, 1, FRONT>(
            output,
            target,
            origin,
            &left,
            &right,
            [capacity::Count::new(counts.1.get())],
            total,
        )
    } {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    unsafe {
        grow_fresh::<_, _, _, _, FRONT>(
            root, target, origin, &left, &right, counts, total, rejected,
        )
    }
}

unsafe fn grow_inline<S, T: From<S>, L: Copy, const FRONT: bool>(
    root: &mut mem::raw::Owner<Header<T, L>>,
    key: &mut Key,
    value: *mut S,
    old: Occupied,
    before: NonZero<u32>,
    total: Totals<L>,
) -> Result<(), assembly::Error> {
    let input = unsafe { &*ptr::from_ref(root.get()) };
    let row = match &old {
        Occupied::Multi(index) => Some(*index),
        _ => None,
    };
    let rejected = match admit::<_, _, 1>(input, [capacity::Count::new(1)], row, total.nodes) {
        Ok(()) => {
            let index = unsafe {
                linked::raw::Vacant::insert_one(&input.nodes, T::from(ptr::read(value)))
                    .into_index()
            };
            let added = unsafe { ends::Exclusive::from_ends(index, index) };
            unsafe { append_links::<_, _, FRONT>(input, key, Some(&old), added, total, row) };
            return Ok(());
        }
        Err(error) => error,
    };
    let current = if FRONT { 1 } else { before.get() };
    let fresh = match Header::<T, L>::try_reserve(current, total.nodes) {
        Ok(fresh) => fresh,
        Err(block) => {
            return Err(match rejected {
                Space::Nodes(shortage) => assembly::Error::Nodes {
                    shortage,
                    allocation: block,
                },
                Space::Descriptors(shortage) => assembly::Error::Descriptors {
                    shortage,
                    allocation: block,
                },
            });
        }
    };
    let output = unsafe { &*ptr::from_ref(fresh.get()) };
    let (mut first, last) = if FRONT {
        let index = unsafe {
            linked::raw::Vacant::insert_one(&output.nodes, T::from(ptr::read(value))).into_index()
        };
        let first = unsafe { ends::Exclusive::from_ends(index, index) };
        let last = unsafe {
            transfer::<T, T, L, L, 1>(
                output,
                input,
                &old,
                [capacity::Count::new(before.get())],
                None,
            )
        };
        drop(unsafe { ptr::read(root) });
        (first, last)
    } else {
        let first = unsafe {
            transfer::<T, T, L, L, 1>(
                output,
                input,
                &old,
                [capacity::Count::new(before.get())],
                None,
            )
        };
        drop(unsafe { ptr::read(root) });
        let index = unsafe {
            linked::raw::Vacant::insert_one(&output.nodes, T::from(ptr::read(value))).into_index()
        };
        (first, unsafe { ends::Exclusive::from_ends(index, index) })
    };
    unsafe { first.append_chain(&output.nodes, last) };
    *key = unsafe { publish_key(output, first, total, None) };
    unsafe { ptr::write(root, fresh) };
    Ok(())
}

unsafe fn initial_pair<A, B, T: From<A> + From<B>, L>(
    root: &Header<T, L>,
    left: *mut A,
    right: *mut B,
    total: Totals<L>,
) -> Key {
    let first = unsafe {
        linked::raw::Vacant::insert_one(&root.nodes, T::from(ptr::read(left))).into_index()
    };
    let last = unsafe {
        linked::raw::Vacant::insert_one(&root.nodes, T::from(ptr::read(right))).into_index()
    };
    unsafe { root.nodes.set_next(first, last) };
    let links = unsafe { ends::Exclusive::from_ends(first, last) };
    unsafe { publish_key(root, links, total, None) }
}

unsafe fn promote_inline<'d, const FRONT: bool>(
    output: &Header<Part<'d>, NonZero<u32>>,
    origin: &mut mem::raw::Owner<Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>>,
    old: Occupied,
    count: NonZero<u32>,
    value: *mut ranges::raw::Owned<'d>,
    total: Totals<NonZero<u32>>,
) -> Key {
    let (mut first, last) = if FRONT {
        let index = unsafe {
            linked::raw::Vacant::insert_one(&output.nodes, Part::Ranges(ptr::read(value), ()))
                .into_index()
        };
        let first = unsafe { ends::Exclusive::from_ends(index, index) };
        let last = unsafe {
            transfer::<_, _, _, _, 1>(
                output,
                origin.get(),
                &old,
                [capacity::Count::new(count.get())],
                None,
            )
        };
        drop(unsafe { ptr::read(origin) });
        (first, last)
    } else {
        let first = unsafe {
            transfer::<_, _, _, _, 1>(
                output,
                origin.get(),
                &old,
                [capacity::Count::new(count.get())],
                None,
            )
        };
        drop(unsafe { ptr::read(origin) });
        let index = unsafe {
            linked::raw::Vacant::insert_one(&output.nodes, Part::Ranges(ptr::read(value), ()))
                .into_index()
        };
        (first, unsafe { ends::Exclusive::from_ends(index, index) })
    };
    unsafe { first.append_chain(&output.nodes, last) };
    unsafe { publish_key(output, first, total, None) }
}

impl Totals<()> {
    fn inline(owner: &storage::NonEmpty<storage::Shared<resident::State<'_>>>) -> Self {
        Self {
            nodes: NonZero::<u32>::MIN,
            logical: (),
            len: owner.len(),
            resident: buffer::Residency::resident(owner),
        }
    }
}

impl Totals<NonZero<u32>> {
    fn ranges(owner: &ranges::raw::Owned<'_>) -> Self {
        Self {
            nodes: NonZero::<u32>::MIN,
            logical: owner.count(),
            len: owner.len,
            resident: owner.resident(),
        }
    }
}

impl<'d> From<ranges::raw::Owned<'d>> for Part<'d> {
    fn from(owner: ranges::raw::Owned<'d>) -> Self {
        Self::Ranges(owner, ())
    }
}

unsafe fn head<T, L>(root: &Header<T, L>, key: &Occupied) -> linked::raw::Index {
    match *key {
        Occupied::Single(index) => index,
        Occupied::Multi(index) => unsafe { root.rows.value(index) }.links.head_raw(),
    }
}

impl<I: Copy, R: Copy> Data<'_, I, R> {
    pub fn len(&self) -> NonZero<usize> {
        match &self.state {
            State::Contiguous { owner, .. } => owner.len(),
            State::Ranges { owner, .. } => owner.len,
            State::Plain { root, key } => match unsafe { key.occupied() } {
                Occupied::Single(index) => unsafe { root.get().nodes.value(index) }.len(),
                Occupied::Multi(index) => unsafe { root.get().rows.value(index) }.totals.len,
            },
            State::Ranged { root, key, .. } => match unsafe { key.occupied() } {
                Occupied::Single(index) => unsafe { root.get().nodes.value(index) }.len(),
                Occupied::Multi(index) => unsafe { root.get().rows.value(index) }.totals.len,
            },
        }
    }

    pub fn count(&self) -> NonZero<u32> {
        let count = match &self.state {
            State::Contiguous { .. } => return NonZero::<u32>::MIN,
            State::Ranges { owner, .. } => owner.count(),
            State::Plain { root, key } => match unsafe { key.occupied() } {
                Occupied::Single(_) => return NonZero::<u32>::MIN,
                Occupied::Multi(index) => unsafe { root.get().rows.value(index) }.totals.nodes,
            },
            State::Ranged { root, key, .. } => match unsafe { key.occupied() } {
                Occupied::Single(index) => unsafe { root.get().nodes.value(index) }.count(),
                Occupied::Multi(index) => unsafe { root.get().rows.value(index) }.totals.logical,
            },
        };
        count
    }

    pub fn part_count(&self) -> NonZero<u32> {
        let count = match &self.state {
            State::Contiguous { .. } | State::Ranges { .. } => return NonZero::<u32>::MIN,
            State::Plain { root, key } => match unsafe { key.occupied() } {
                Occupied::Single(_) => return NonZero::<u32>::MIN,
                Occupied::Multi(index) => unsafe { root.get().rows.value(index) }.totals.nodes,
            },
            State::Ranged { root, key, .. } => match unsafe { key.occupied() } {
                Occupied::Single(_) => return NonZero::<u32>::MIN,
                Occupied::Multi(index) => unsafe { root.get().rows.value(index) }.totals.nodes,
            },
        };
        count
    }

    pub fn front(&self) -> storage::NonEmpty<&[u8]> {
        let bytes = match &self.state {
            State::Contiguous { owner, .. } => owner.as_ref(),
            State::Ranges { owner, .. } => owner.first(),
            State::Plain { root, key } => {
                let index = match unsafe { key.occupied() } {
                    Occupied::Single(index) => index,
                    Occupied::Multi(index) => {
                        unsafe { root.get().rows.value(index) }.links.head_raw()
                    }
                };
                unsafe { root.get().nodes.value(index) }.as_ref()
            }
            State::Ranged { root, key, .. } => {
                let index = match unsafe { key.occupied() } {
                    Occupied::Single(index) => index,
                    Occupied::Multi(index) => {
                        unsafe { root.get().rows.value(index) }.links.head_raw()
                    }
                };
                unsafe { root.get().nodes.value(index) }.first()
            }
        };
        // SAFETY: every stored node and range was issued with positive length.
        unsafe { storage::NonEmpty::assume(bytes) }
    }

    pub fn contiguous(&self) -> Option<&[u8]> {
        match &self.state {
            State::Contiguous { owner, .. } => Some(owner.as_ref()),
            State::Ranges { owner, .. } => owner.contiguous(),
            State::Plain { root, key } => match unsafe { key.occupied() } {
                Occupied::Single(index) => Some(unsafe { root.get().nodes.value(index) }.as_ref()),
                Occupied::Multi(_) => None,
            },
            State::Ranged { root, key, .. } => match unsafe { key.occupied() } {
                Occupied::Single(index) => match unsafe { root.get().nodes.value(index) } {
                    Part::Contiguous(owner) => Some(owner.as_ref()),
                    Part::Ranges(owner, _) => owner.contiguous(),
                },
                Occupied::Multi(_) => None,
            },
        }
    }
}

impl<I: Copy, R: Copy> buffer::Residency for Data<'_, I, R> {
    fn resident(&self) -> usize {
        match &self.state {
            State::Contiguous { owner, .. } => buffer::Residency::resident(owner),
            State::Ranges { owner, .. } => owner.resident(),
            State::Plain { root, key } => match unsafe { key.occupied() } {
                Occupied::Single(index) => {
                    buffer::Residency::resident(unsafe { root.get().nodes.value(index) })
                }
                Occupied::Multi(index) => unsafe { root.get().rows.value(index) }.totals.resident,
            },
            State::Ranged { root, key, .. } => match unsafe { key.occupied() } {
                Occupied::Single(index) => unsafe { root.get().nodes.value(index) }.resident(),
                Occupied::Multi(index) => unsafe { root.get().rows.value(index) }.totals.resident,
            },
        }
    }
}

impl<'d> Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>> {
    /// # Safety
    /// key is an unchanged live partition in this root.
    pub unsafe fn len(&self, key: &Key) -> usize {
        match key.state() {
            None => 0,
            Some(Occupied::Single(index)) => unsafe { self.nodes.value(index) }.len().get(),
            Some(Occupied::Multi(index)) => unsafe { self.rows.value(index) }.totals.len.get(),
        }
    }

    /// # Safety
    /// key is an unchanged live partition in this root.
    pub unsafe fn count(&self, key: &Key) -> segments::Count {
        match key.state() {
            None => segments::Count::EMPTY,
            Some(Occupied::Single(_)) => segments::Count::ONE,
            Some(Occupied::Multi(index)) => {
                segments::Count::new(unsafe { self.rows.value(index) }.totals.nodes.get())
            }
        }
    }

    /// # Safety
    /// key is an unchanged live partition in this root for the returned borrow.
    pub unsafe fn contiguous<'a>(&'a self, key: &'a Key) -> Option<&'a [u8]> {
        match key.state() {
            None => Some(&[]),
            Some(Occupied::Single(index)) => Some(unsafe { self.nodes.value(index) }.as_ref()),
            Some(Occupied::Multi(_)) => None,
        }
    }
}

impl<T, L> Header<T, L> {
    /// # Safety
    /// key is the unchanged sole partition in this original root.
    pub unsafe fn usage(&self, key: &Key) -> segments::Plan {
        match key.state() {
            None => segments::Plan {
                segments: 0,
                chains: 0,
            },
            Some(Occupied::Single(_)) => segments::Plan {
                segments: 1,
                chains: 0,
            },
            Some(Occupied::Multi(index)) => segments::Plan {
                segments: unsafe { self.rows.value(index) }.totals.nodes.get() as usize,
                chains: 1,
            },
        }
    }
}

impl<'d> Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>> {
    /// # Safety
    /// key owns an unchanged live partition in self for the returned borrow.
    pub unsafe fn runs<'a>(
        &'a self,
        key: &'a Key,
    ) -> (
        usize,
        linked::Iter<'a, storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
    ) {
        let (len, first) = match key.state() {
            None => (0, linked::raw::Index::NONE),
            Some(Occupied::Single(index)) => {
                (unsafe { self.nodes.value(index) }.len().get(), index)
            }
            Some(Occupied::Multi(index)) => {
                let row = unsafe { self.rows.value(index) };
                (row.totals.len.get(), row.links.head_raw())
            }
        };
        (len, unsafe { linked::Iter::new(&self.nodes, first) })
    }
}

/// # Safety
/// This static phase owns the initialized single node or complete row
/// partition at index in this retained root.
unsafe fn clear<const MANY: bool, T, L>(root: &Header<T, L>, index: linked::raw::Index) {
    if MANY {
        let row = unsafe { linked::raw::Live::detached(&root.rows, index) };
        drop(unsafe { linked::raw::Drain::new(&root.nodes, row.get().links.head_raw()) });
        drop(row);
    } else {
        drop(unsafe { linked::raw::Live::detached(&root.nodes, index) });
    }
}

unsafe fn suffix<'d>(
    root: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
    key: &mut Key,
    head: linked::raw::Index,
    rest: NonZero<u32>,
    freedlen: usize,
    freedmem: usize,
    donor: Option<linked::raw::Index>,
) {
    if let Occupied::Multi(index) = unsafe { key.occupied() } {
        if rest.get() > 1 {
            let row = unsafe { &mut *root.rows.value_ptr(index) };
            row.links = unsafe { ends::Exclusive::from_ends(head, row.links.tail_raw()) };
            row.totals.nodes = rest;
            row.totals.len = unsafe { NonZero::new_unchecked(row.totals.len.get() - freedlen) };
            row.totals.resident -= freedmem;
            return;
        }
        if donor != Some(index) {
            drop(unsafe { linked::raw::Live::detached(&root.rows, index) });
        }
    }
    *key = Key::single(head);
}

impl<'d> Data<'d, (), Infallible> {
    /// # Safety
    /// amount is a positive strict prefix of this unchanged source. N is zero
    /// or one. The exclusive loan lasts through admission and final consumption.
    pub unsafe fn cut<const N: usize>(&mut self, amount: NonZero<usize>) -> Cut<'_, 'd, N> {
        let mut charge = [Charge::default(); N];
        let detail = match &mut self.state {
            State::Contiguous { owner, .. } => {
                if N == 1 {
                    let value =
                        Charge::from_owner(amount.get(), buffer::Residency::resident(owner));
                    for item in &mut charge {
                        *item = value;
                    }
                }
                Detail { contiguous: amount }
            }
            State::Plain { root, key } => {
                let (selected, value) = unsafe { select_plain::<N>(root.get(), key, amount) };
                charge = value;
                Detail {
                    plain: ManuallyDrop::new(selected),
                }
            }
            State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match *ranges {},
        };
        Cut {
            source: self,
            charge,
            detail,
        }
    }
}

unsafe fn select_plain<'d, const N: usize>(
    root: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
    key: &Key,
    amount: NonZero<usize>,
) -> (Selection<'d>, [Charge; N]) {
    let mut charge = [Charge::default(); N];
    let (before, first) = match unsafe { key.occupied() } {
        Occupied::Single(index) => {
            let owner = unsafe { &mut *root.nodes.value_ptr(index) };
            let resident = buffer::Residency::resident(owner);
            if N == 1 {
                for item in &mut charge {
                    *item = Charge::from_owner(amount.get(), resident);
                }
            }
            let prefix = Totals {
                nodes: NonZero::<u32>::MIN,
                logical: (),
                len: amount,
                resident,
            };
            return (
                Selection {
                    first: index,
                    last: linked::raw::Index::NONE,
                    next: index,
                    taken: 0,
                    prefix,
                    rest: NonZero::<u32>::MIN,
                    edge_mem: resident,
                    boundary: Some(Boundary {
                        source: owner,
                        amount,
                    }),
                },
                charge,
            );
        }
        Occupied::Multi(index) => {
            let row = unsafe { root.rows.value(index) };
            (row.totals.nodes, row.links.head_raw())
        }
    };
    let mut next = first;
    let mut last = linked::raw::Index::NONE;
    let mut taken = 0u32;
    let mut retained = 0usize;
    let mut left = amount;
    let (boundary, edge_mem) = loop {
        let owner = unsafe { &mut *root.nodes.value_ptr(next) };
        let len = owner.len().get();
        let resident = buffer::Residency::resident(owner);
        if N == 1 && resident != 0 {
            for item in &mut charge {
                item.logical_bytes += left.get().min(len);
                item.resident_bytes += resident;
                item.owners += 1;
            }
        }
        if left.get() < len {
            break (
                Some(Boundary {
                    source: owner,
                    amount: left,
                }),
                resident,
            );
        }
        taken += 1;
        retained += resident;
        last = next;
        next = unsafe { root.nodes.next(next) };
        match NonZero::new(left.get() - len) {
            Some(rest) => left = rest,
            None => break (None, 0),
        }
    };
    let nodes = unsafe { NonZero::new_unchecked(taken + u32::from(boundary.is_some())) };
    let rest = unsafe { NonZero::new_unchecked(before.get() - taken) };
    let prefix = Totals {
        nodes,
        logical: (),
        len: amount,
        resident: retained + edge_mem,
    };
    (
        Selection {
            first,
            last,
            next,
            taken,
            prefix,
            rest,
            edge_mem,
            boundary,
        },
        charge,
    )
}

impl<const N: usize> Cut<'_, '_, N> {
    pub fn charges(&self) -> [Charge; N] {
        self.charge
    }

    pub fn resident(&self) -> usize {
        if const { N == 1 } {
            return self.charge[0].resident_bytes;
        }
        match &self.source.state {
            State::Contiguous { owner, .. } => buffer::Residency::resident(owner),
            State::Plain { .. } => unsafe { self.detail.plain.prefix.resident },
            State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match *ranges {},
        }
    }

    pub fn split(&self) -> [Charge; N] {
        let mut output = [Charge::default(); N];
        if N == 1 {
            let resident = match &self.source.state {
                State::Contiguous { .. } => self.charge[0].resident_bytes,
                State::Plain { .. } => unsafe { self.detail.plain.edge_mem },
                State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match *ranges {},
            };
            for item in &mut output {
                *item = Charge::from_split(resident);
            }
        }
        output
    }

    pub fn released(&self) -> [Charge; N] {
        let mut output = self.charge;
        for (charge, split) in output.iter_mut().zip(self.split()) {
            charge.resident_bytes -= split.resident_bytes;
            charge.owners -= split.owners;
        }
        output
    }
}

impl<'d, const N: usize> AsRef<Data<'d, (), Infallible>> for Cut<'_, 'd, N> {
    fn as_ref(&self) -> &Data<'d, (), Infallible> {
        self.source
    }
}

impl<'d, const N: usize> Cut<'_, 'd, N> {
    pub fn write(
        self,
        output: &mut MaybeUninit<Data<'d, (), Infallible>>,
    ) -> Result<(), segments::Error> {
        let Self {
            source,
            detail,
            charge: _,
        } = self;
        let place = ptr::addr_of_mut!(source.state);
        let output = unsafe { ptr::addr_of_mut!((*output.as_mut_ptr()).state) };
        match &mut source.state {
            State::Contiguous { owner, .. } => {
                let amount = unsafe { detail.contiguous };
                let edge = buffer::raw::Retain::try_retain(owner.as_inner().owner())
                    .map_err(segments::Error::Retain)?;
                // SAFETY: the original exclusive loan retains this strict prefix.
                let owner = unsafe { owner.split(amount, edge) };
                unsafe { ptr::write(output, State::Contiguous { owner, inline: () }) };
                Ok(())
            }
            State::Plain { root, key } => {
                let selected = unsafe { ManuallyDrop::into_inner(detail.plain) };

                let pointer = ptr::from_ref(root.get());
                let input = unsafe { &*pointer };
                let cut = match selected.boundary {
                    Some(boundary) => {
                        let owner = unsafe { &mut *boundary.source };
                        let edge = buffer::raw::Retain::try_retain(owner.as_inner().owner())
                            .map_err(segments::Error::Retain)?;
                        Some((owner, edge, boundary.amount))
                    }
                    None => None,
                };
                if selected.prefix.nodes.get() == 1 {
                    let owner = match cut {
                        Some((owner, edge, amount)) => unsafe { owner.split(amount, edge) },
                        None => unsafe { input.nodes.take::<_, true>(selected.first) },
                    };
                    unsafe {
                        suffix(
                            input,
                            key,
                            selected.next,
                            selected.rest,
                            selected.prefix.len.get(),
                            selected.prefix.resident - selected.edge_mem,
                            None,
                        )
                    };
                    if selected.rest.get() == 1 {
                        let rest = unsafe { input.nodes.take::<_, true>(selected.next) };
                        let original = unsafe { ptr::read(root) };
                        unsafe {
                            ptr::write(
                                place,
                                State::Contiguous {
                                    owner: rest,
                                    inline: (),
                                },
                            )
                        };
                        drop(original);
                    }
                    unsafe { ptr::write(output, State::Contiguous { owner, inline: () }) };
                    return Ok(());
                }
                if selected.rest.get() == 1 {
                    let row = unsafe { key.multi_index() };
                    let split = match cut {
                        Some((owner, edge, amount)) => Some(unsafe { owner.split(amount, edge) }),
                        None => None,
                    };
                    let (rest, vacancy) =
                        unsafe { linked::raw::Live::detached(&input.nodes, selected.next) }.take();
                    let original = unsafe { ptr::read(root) };
                    unsafe {
                        ptr::write(
                            place,
                            State::Contiguous {
                                owner: rest,
                                inline: (),
                            },
                        )
                    };
                    let split = match split {
                        Some(owner) => unsafe { vacancy.insert(owner).into_index() },
                        None => {
                            drop(vacancy);
                            linked::raw::Index::NONE
                        }
                    };
                    unsafe { input.nodes.set_next(selected.last, split) };
                    let tail = if split == linked::raw::Index::NONE {
                        selected.last
                    } else {
                        split
                    };
                    let links = unsafe { ends::Exclusive::from_ends(selected.first, tail) };
                    let key = unsafe { publish_key(input, links, selected.prefix, Some(row)) };
                    unsafe {
                        ptr::write(
                            output,
                            State::Plain {
                                root: original,
                                key,
                            },
                        )
                    };
                    return Ok(());
                }
                unsafe { mem::raw::Edge::try_retain(input) }.map_err(segments::Error::Retain)?;
                let retained = unsafe { mem::raw::Owner::from_raw(ptr::NonNull::from(input)) };
                input
                    .nodes
                    .check(capacity::Count::new(u32::from(cut.is_some())))
                    .map_err(segments::Error::SegmentCapacity)?;
                input
                    .rows
                    .check(capacity::Count::new(1))
                    .map_err(segments::Error::ChainCapacity)?;
                let split = match cut {
                    Some((owner, edge, amount)) => {
                        let owner = unsafe { owner.split(amount, edge) };
                        unsafe { linked::raw::Vacant::insert_one(&input.nodes, owner).into_index() }
                    }
                    None => linked::raw::Index::NONE,
                };
                unsafe {
                    suffix(
                        input,
                        key,
                        selected.next,
                        selected.rest,
                        selected.prefix.len.get(),
                        selected.prefix.resident - selected.edge_mem,
                        None,
                    )
                };
                unsafe { input.nodes.set_next(selected.last, split) };
                let tail = if split == linked::raw::Index::NONE {
                    selected.last
                } else {
                    split
                };
                let links = unsafe { ends::Exclusive::from_ends(selected.first, tail) };
                let key = unsafe { publish_key(input, links, selected.prefix, None) };
                unsafe {
                    ptr::write(
                        output,
                        State::Plain {
                            root: retained,
                            key,
                        },
                    )
                };
                Ok(())
            }
            State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match *ranges {},
        }
    }
}

unsafe fn write_node<'a, 'd, R: Copy>(
    root: &'a Header<Part<'d>, NonZero<u32>>,
    index: linked::raw::Index,
    output: *mut Option<Data<'d, (), R>>,
    ranges: R,
) -> linked::raw::Vacant<Part<'d>, &'a linked::raw::Store<Part<'d>>> {
    let state = match unsafe { &mut *root.nodes.value_ptr(index) } {
        Part::Contiguous(owner) => State::Contiguous {
            owner: unsafe { ptr::read(owner) },
            inline: (),
        },
        Part::Ranges(owner, _) => State::Ranges {
            owner: unsafe { ptr::read(owner) },
            ranges,
        },
    };
    unsafe {
        ptr::write(output, Some(Data { state }));
        root.nodes.set_next(index, index);
        linked::raw::Vacant::detached(&root.nodes, index)
    }
}

impl<const N: usize> Cut<'_, '_, N> {
    pub fn discard(self) {
        let Self {
            source,
            detail,
            charge: _,
        } = self;
        let output = ptr::addr_of_mut!(source.state);
        match &mut source.state {
            State::Contiguous { owner, .. } => unsafe { owner.consume(detail.contiguous) },
            State::Plain { root, key } => {
                let selected = unsafe { ManuallyDrop::into_inner(detail.plain) };
                if let Some(boundary) = selected.boundary {
                    unsafe { boundary.discard() };
                }
                let input = unsafe { &*ptr::from_ref(root.get()) };
                unsafe {
                    suffix(
                        input,
                        key,
                        selected.next,
                        selected.rest,
                        selected.prefix.len.get(),
                        selected.prefix.resident - selected.edge_mem,
                        None,
                    )
                };
                if selected.rest.get() == 1 {
                    let owner = unsafe { input.nodes.take::<_, true>(selected.next) };
                    let original = unsafe { ptr::read(root) };
                    unsafe { ptr::write(output, State::Contiguous { owner, inline: () }) };
                    unsafe {
                        retire_prefix(&input.nodes, selected.first, selected.last, selected.taken)
                    };
                    drop(original);
                } else {
                    unsafe {
                        retire_prefix(&input.nodes, selected.first, selected.last, selected.taken)
                    };
                }
            }
            State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match *ranges {},
        }
    }
}

unsafe fn retire_prefix<T>(
    nodes: &linked::raw::Store<T>,
    first: linked::raw::Index,
    last: linked::raw::Index,
    count: u32,
) {
    if count != 0 {
        unsafe { nodes.set_next(last, linked::raw::Index::NONE) };
        drop(unsafe { linked::raw::Drain::new(nodes, first) });
    }
}

unsafe fn discard_plain<'d>(
    root: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
    key: &mut Key,
    selected: Selection<'d>,
) {
    if let Some(boundary) = selected.boundary {
        unsafe { boundary.discard() };
    }
    unsafe {
        suffix(
            root,
            key,
            selected.next,
            selected.rest,
            selected.prefix.len.get(),
            selected.prefix.resident - selected.edge_mem,
            None,
        )
    };
    unsafe { retire_prefix(&root.nodes, selected.first, selected.last, selected.taken) };
}

/// # Safety
/// The distinct roots retain this unchanged proper prefix and its nonempty suffix.
/// All output nodes are admitted; split is the installed frontier node or NONE.
unsafe fn take_plain_foreign<'d>(
    input: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
    source: &mut Key,
    output: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
    selected: &Selection<'d>,
    split: linked::raw::Index,
) -> ends::Exclusive<linked::raw::Index> {
    let mut links = if split == linked::raw::Index::NONE {
        ends::Exclusive::empty()
    } else {
        unsafe { ends::Exclusive::from_ends(split, split) }
    };
    unsafe {
        suffix(
            input,
            source,
            selected.next,
            selected.rest,
            selected.prefix.len.get(),
            selected.prefix.resident - selected.edge_mem,
            None,
        )
    };
    if selected.taken != 0 {
        let reserve = unsafe {
            linked::raw::Reserve::new(&output.nodes, capacity::Count::new(selected.taken))
        };
        unsafe {
            reserve.move_through::<false>(&input.nodes, selected.first, selected.last, &mut links)
        };
    }
    links
}

unsafe fn pop_plain<'d, R: Copy>(
    root: *mut mem::raw::Owner<Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>>,
    output: *mut State<'d, (), R>,
    index: linked::raw::Index,
    len: usize,
) -> usize {
    let input = unsafe { (*root).get() };
    let row = unsafe { &mut *input.rows.value_ptr(index) };
    let head = row.links.head_raw();
    let stored = unsafe { input.nodes.value(head) };
    let resident = buffer::Residency::resident(stored);
    let _owner = unsafe { ptr::read(stored.as_inner().owner()) };
    if row.totals.nodes.get() == 2 {
        let tail = row.links.tail_raw();
        drop(unsafe { linked::raw::Live::detached(&input.rows, index) });
        drop(unsafe { linked::raw::Vacant::detached(&input.nodes, head) });
        let rest = unsafe { input.nodes.take::<_, true>(tail) };
        let original = unsafe { ptr::read(root) };
        unsafe {
            ptr::write(
                output,
                State::Contiguous {
                    owner: rest,
                    inline: (),
                },
            )
        };
        drop(original);
    } else {
        unsafe { row.remove_front(input.nodes.next(head), len, resident) };
        drop(unsafe { linked::raw::Vacant::detached(&input.nodes, head) });
    }
    resident
}

unsafe fn retire_ranged<'d, R: Copy>(
    root: *mut mem::raw::Owner<Header<Part<'d>, NonZero<u32>>>,
    output: *mut Option<Data<'d, (), R>>,
    row: Option<linked::raw::Index>,
    head: linked::raw::Index,
    len: usize,
    resident: usize,
    ranges: R,
) {
    let input = unsafe { (*root).get() };
    match row {
        None => {
            let original = unsafe { ptr::read(root) };
            unsafe { ptr::write(output, None) };
            drop(unsafe { linked::raw::Vacant::detached(&input.nodes, head) });
            drop(original);
        }
        Some(index) => {
            let row = unsafe { &mut *input.rows.value_ptr(index) };
            let after = unsafe { input.nodes.next(head) };
            if row.totals.nodes.get() == 2 {
                drop(unsafe { linked::raw::Vacant::detached(&input.nodes, head) });
                drop(unsafe { linked::raw::Live::detached(&input.rows, index) });
                let original = unsafe { ptr::read(root) };
                drop(unsafe { write_node(input, after, output, ranges) });
                drop(original);
            } else {
                drop(unsafe { linked::raw::Vacant::detached(&input.nodes, head) });
                row.totals.logical =
                    unsafe { NonZero::new_unchecked(row.totals.logical.get() - 1) };
                unsafe { row.remove_front(after, len, resident) };
            }
        }
    }
}

unsafe fn copy_whole<'d>(
    root: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
    key: &mut Key,
    original: Occupied,
    mut output: *mut u8,
) {
    *key = Key::EMPTY;
    match original {
        Occupied::Single(index) => {
            let owner = unsafe { linked::raw::Live::detached(&root.nodes, index) };
            let bytes = owner.get().as_ref();
            unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), output, bytes.len()) };
        }
        Occupied::Multi(index) => {
            let row = unsafe { linked::raw::Live::detached(&root.rows, index) };
            let nodes = unsafe { linked::raw::Drain::new(&root.nodes, row.get().links.head_raw()) };
            for owner in nodes {
                let bytes = owner.get().as_ref();
                unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), output, bytes.len()) };
                output = unsafe { output.add(bytes.len()) };
            }
            drop(row);
        }
    }
}

unsafe fn append_input<'d, const N: usize, I: Copy>(
    pool: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
    target: &mut Key,
    source: &mut Data<'d, I, Infallible>,
) -> Result<(), segments::Error> {
    match &mut source.state {
        State::Contiguous { owner, .. } => unsafe { insert_node(pool, target, owner) }?,
        State::Plain { root, key } => {
            let right = unsafe { key.occupied() };
            match target.state() {
                None if N == 0 => *target = unsafe { ptr::read(key) },
                left => {
                    let input = if const { N == 0 } { pool } else { root.get() };
                    let added = unsafe { input.totals(&right) };
                    let total = match &left {
                        None => added,
                        Some(left) => unsafe { pool.totals(left) }.try_join(added)?,
                    };
                    if const { N == 0 } {
                        unsafe {
                            append::<_, _, 0, 0>(pool, target, left, right, [], [], total)?;
                        }
                    } else {
                        unsafe {
                            append::<_, _, 1, 0>(
                                pool,
                                target,
                                left,
                                right,
                                [(input, capacity::Count::new(added.nodes.get()))],
                                [],
                                total,
                            )?;
                        }
                    }
                }
            }
            let original = unsafe { ptr::read(root) };
            drop(original);
            return Ok(());
        }
        State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match *ranges {},
    }
    Ok(())
}

unsafe fn insert_node<'d>(
    pool: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
    key: &mut Key,
    owner: &mut storage::NonEmpty<storage::Shared<resident::State<'d>>>,
) -> Result<(), segments::Error> {
    let Some(state) = key.state() else {
        let Some(node) = linked::raw::Vacant::try_new(&pool.nodes) else {
            return Err(segments::Error::SegmentCapacity(capacity::Shortage::ONE));
        };
        *key = Key::single(unsafe { node.insert(ptr::read(owner)).into_index() });
        return Ok(());
    };
    let prior = unsafe { pool.totals(&state) };
    let Some(nodes) = prior.nodes.checked_add(1) else {
        let error = total::Error::Count(assembly::Overflow {
            current: segments::Count::new(prior.nodes.get()),
            added: segments::Count::ONE,
        });
        return Err(error.into());
    };
    let Some(len) = prior.len.checked_add(owner.len().get()) else {
        let error = total::Error::Logical(assembly::Overflow {
            current: prior.len.get(),
            added: owner.len().get(),
        });
        return Err(error.into());
    };
    let resident = total::Error::resident(prior.resident, buffer::Residency::resident(owner))?;
    let totals = Totals {
        nodes,
        logical: (),
        len,
        resident,
    };
    if let Err(error) = pool.nodes.check(capacity::Count::new(1)) {
        return Err(segments::Error::SegmentCapacity(error));
    }
    match state {
        Occupied::Single(first) => {
            let Some(row) = linked::raw::Vacant::try_new(&pool.rows) else {
                return Err(segments::Error::ChainCapacity(capacity::Shortage::ONE));
            };
            let index = unsafe {
                linked::raw::Vacant::insert_one(&pool.nodes, ptr::read(owner)).into_index()
            };
            unsafe { pool.nodes.set_next(first, index) };
            let links = unsafe { ends::Exclusive::from_ends(first, index) };
            *key = Key::multi(unsafe { row.insert(Descriptor { links, totals }).into_index() });
        }
        Occupied::Multi(row) => {
            let index = unsafe {
                linked::raw::Vacant::insert_one(&pool.nodes, ptr::read(owner)).into_index()
            };
            let row = unsafe { &mut *pool.rows.value_ptr(row) };
            unsafe { row.links.append_end(&pool.nodes, index) };
            row.totals = totals;
        }
    }
    Ok(())
}

enum Group<'a, 'd, R: Copy = ()> {
    Contiguous(&'a NonEmpty<storage::Shared<resident::State<'d>>>),
    Ranges(&'a ranges::raw::Owned<'d>, R),
}

impl<'a, 'd> From<&'a Part<'d>> for Group<'a, 'd> {
    fn from(part: &'a Part<'d>) -> Self {
        match part {
            Part::Contiguous(owner) => Self::Contiguous(owner),
            Part::Ranges(owner, _) => Self::Ranges(owner, ()),
        }
    }
}

impl<'a, 'd> From<&'a NonEmpty<storage::Shared<resident::State<'d>>>> for Group<'a, 'd> {
    fn from(owner: &'a NonEmpty<storage::Shared<resident::State<'d>>>) -> Self {
        Self::Contiguous(owner)
    }
}

impl<R: Copy> Group<'_, '_, R> {
    fn charge(self, total: &mut Charge) {
        let (logical, resident) = match self {
            Self::Contiguous(owner) => (owner.len().get(), buffer::Residency::resident(owner)),
            Self::Ranges(owner, _) => (owner.len.get(), owner.resident()),
        };
        if resident != 0 {
            add_charge(total, logical, resident, 1);
        }
    }
}

fn add_charge(total: &mut Charge, logical: usize, resident: usize, owners: usize) {
    total.logical_bytes += logical;
    total.resident_bytes += resident;
    total.owners += owners;
}

fn reclaim<'d, T>(mut nodes: linked::raw::Drain<'_, T>, total: &mut Charge)
where
    for<'a> Group<'a, 'd>: From<&'a T>,
{
    while let Some(node) = nodes.next() {
        Group::from(node.get()).charge(total);
        drop(node);
    }
    forget(nodes);
}

unsafe fn charge_key<'d, T, L>(root: &Header<T, L>, key: &Key, total: &mut Charge)
where
    for<'a> Group<'a, 'd>: From<&'a T>,
{
    let nodes = unsafe { linked::Iter::new(&root.nodes, head(root, &key.occupied())) };
    for owner in nodes {
        Group::from(owner).charge(total);
    }
}

impl<I: Copy, R: Copy> Data<'_, I, R> {
    pub fn charge(&self) -> Charge {
        let mut total = Charge::default();
        match &self.state {
            State::Contiguous { owner, .. } => Group::<()>::Contiguous(owner).charge(&mut total),
            State::Ranges { owner, ranges } => Group::Ranges(owner, *ranges).charge(&mut total),
            State::Plain { root, key } => unsafe { charge_key(root.get(), key, &mut total) },
            State::Ranged { root, key, .. } => unsafe { charge_key(root.get(), key, &mut total) },
        }
        total
    }
}

unsafe fn release_key<'d, T, L>(
    root: &mut mem::raw::Owner<Header<T, L>>,
    key: &Key,
    total: &mut Charge,
) where
    for<'a> Group<'a, 'd>: From<&'a T>,
{
    let input = root.get();
    match unsafe { key.occupied() } {
        Occupied::Single(index) => reclaim(
            unsafe { linked::raw::Drain::new(&input.nodes, index) },
            total,
        ),
        Occupied::Multi(index) => {
            let row = unsafe { linked::raw::Live::detached(&input.rows, index) };
            reclaim(
                unsafe { linked::raw::Drain::new(&input.nodes, row.get().links.head_raw()) },
                total,
            );
            drop(row);
        }
    }
    unsafe { ptr::drop_in_place(root) };
}

pub enum Progress {
    Input,
    Copying {
        offset: usize,
        output: storage::Owned,
    },
}

pub struct Normalize<'d, R: Copy = ()> {
    source: Option<Data<'d, (), R>>,
    progress: Progress,
}

impl<'d, R: Copy> From<Option<Data<'d, (), R>>> for Normalize<'d, R> {
    fn from(source: Option<Data<'d, (), R>>) -> Self {
        Self {
            source,
            progress: Progress::Input,
        }
    }
}

impl<'d, R: Copy> Normalize<'d, R> {
    pub fn try_step<const RETAIN: bool>(
        &mut self,
        budget: NonZero<usize>,
        parts: &Count,
    ) -> Result<ControlFlow<storage::Shared<resident::State<'d>>, ()>, storage::AllocError> {
        // SAFETY: these private fields remain one unchanged normalization.
        unsafe {
            self.progress
                .try_step::<RETAIN>(&mut self.source, budget, parts)
        }
    }
}

pub struct Iter<'a, 'd, I: Copy = (), R: Copy = ()> {
    source: &'a Data<'d, I, R>,
    node: *const (),
    range: u32,
}

impl<'a, 'd, I: Copy, R: Copy> Iter<'a, 'd, I, R> {
    fn first_range(part: &Part<'_>) -> u32 {
        match part {
            Part::Contiguous(_) => 0,
            Part::Ranges(owner, _) => owner.first,
        }
    }

    fn next_node(&mut self, node: &'a linked::raw::Node<Part<'d>>) {
        self.node = match &self.source.state {
            State::Ranged { root, .. } => match node.next::<()>().get() {
                Some(index) => ptr::from_ref(unsafe { root.get().nodes.slot(index) }).cast(),
                None => ptr::null(),
            },
            _ => ptr::null(),
        };
        if let Some(node) = unsafe { self.node.cast::<linked::raw::Node<Part<'d>>>().as_ref() } {
            self.range = Self::first_range(unsafe { &*node.value_ptr() });
        }
    }
}

impl<'a, 'd, I: Copy, R: Copy> Iterator for Iter<'a, 'd, I, R> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        if let State::Plain { root, .. } = &self.source.state {
            let node = unsafe {
                self.node
                    .cast::<linked::raw::Node<NonEmpty<storage::Shared<resident::State<'d>>>>>()
                    .as_ref()
            }?;
            let owner: &'a NonEmpty<storage::Shared<resident::State<'d>>> =
                unsafe { &*node.value_ptr() };
            self.node = match node.next::<()>().get() {
                Some(index) => ptr::from_ref(unsafe { root.get().nodes.slot(index) }).cast(),
                None => ptr::null(),
            };
            return Some(owner.as_ref());
        }
        loop {
            if let Some(node) = unsafe { self.node.cast::<linked::raw::Node<Part<'d>>>().as_ref() }
            {
                let part: &'a Part<'d> = unsafe { &*node.value_ptr() };
                match part {
                    Part::Contiguous(owner) => {
                        self.next_node(node);
                        return Some(owner.as_ref());
                    }
                    Part::Ranges(owner, _) => {
                        if let Some(bytes) = unsafe { owner.next::<false>(&mut self.range) } {
                            return Some(bytes);
                        }
                        self.next_node(node);
                    }
                }
            } else {
                return match &self.source.state {
                    State::Plain { .. } | State::Ranged { .. } => None,
                    State::Contiguous { owner, .. } if self.range == 0 => {
                        self.range = 1;
                        Some(owner.as_ref())
                    }
                    State::Contiguous { .. } => None,
                    State::Ranges { owner, .. } => unsafe { owner.next::<false>(&mut self.range) },
                };
            }
        }
    }
}

impl<I: Copy, R: Copy> iter::FusedIterator for Iter<'_, '_, I, R> {}

enum Current<'a, 'd, R: Copy> {
    Contiguous(Option<&'a [u8]>),
    Ranges(ranges::raw::Iter<'a, 'd, true>, R),
}

impl<'a, 'd, R: Copy> Current<'a, 'd, R> {
    fn part(part: &'a Part<'d>, ranges: R) -> Self {
        match part {
            Part::Contiguous(owner) => Self::Contiguous(Some(owner.as_ref())),
            Part::Ranges(owner, _) => Self::Ranges(owner.iter::<true>(), ranges),
        }
    }

    fn next(&mut self) -> Option<&'a [u8]> {
        match self {
            Self::Contiguous(bytes) => bytes.take(),
            Self::Ranges(ranges, _) => ranges.next(),
        }
    }
}

#[derive(Clone)]
enum Parts<'a, 'd, R: Copy> {
    Ranged(linked::Iter<'a, Part<'d>>, R),
    Plain(linked::Iter<'a, NonEmpty<storage::Shared<resident::State<'d>>>>),
}

#[derive(Clone)]
pub struct Cursor<'a, 'd, R: Copy = ()> {
    ranges: Option<(ranges::raw::Iter<'a, 'd, true>, R)>,
    parts: Option<Parts<'a, 'd, R>>,
    current: &'a [u8],
    rest: usize,
}

impl<'a, 'd, R: Copy> Cursor<'a, 'd, R> {
    fn new<I: Copy>(source: &'a Data<'d, I, R>) -> Self {
        let (current, ranges, parts, rest) = match &source.state {
            State::Contiguous { owner, .. } => (owner.as_ref(), None, None, owner.len().get()),
            State::Ranges { owner, ranges } => (
                &[][..],
                Some((owner.iter::<true>(), *ranges)),
                None,
                owner.len.get(),
            ),
            State::Plain { root, key } => {
                return unsafe { Self::plain(root.get(), key.occupied()) };
            }
            State::Ranged { root, key, ranges } => match unsafe { key.occupied() } {
                Occupied::Single(index) => match unsafe { root.get().nodes.value(index) } {
                    Part::Contiguous(owner) => (owner.as_ref(), None, None, owner.len().get()),
                    Part::Ranges(owner, _) => (
                        &[][..],
                        Some((owner.iter::<true>(), *ranges)),
                        None,
                        owner.len.get(),
                    ),
                },
                Occupied::Multi(index) => {
                    let row = unsafe { root.get().rows.value(index) };
                    (
                        &[][..],
                        None,
                        Some(Parts::Ranged(
                            unsafe { linked::Iter::new(&root.get().nodes, row.links.head_raw()) },
                            *ranges,
                        )),
                        row.totals.len.get(),
                    )
                }
            },
        };
        let mut cursor = Self {
            ranges,
            parts,
            current,
            rest,
        };
        if cursor.current.is_empty() {
            cursor.current = cursor.next_run();
        }
        cursor
    }

    unsafe fn plain(
        root: &'a Header<NonEmpty<storage::Shared<resident::State<'d>>>>,
        key: Occupied,
    ) -> Self {
        let (current, parts, rest) = match key {
            Occupied::Single(index) => {
                let owner = unsafe { root.nodes.value(index) };
                (owner.as_ref(), None, owner.len().get())
            }
            Occupied::Multi(index) => {
                let row = unsafe { root.rows.value(index) };
                (
                    &[][..],
                    Some(Parts::Plain(unsafe {
                        linked::Iter::new(&root.nodes, row.links.head_raw())
                    })),
                    row.totals.len.get(),
                )
            }
        };
        let mut cursor = Self {
            ranges: None,
            parts,
            current,
            rest,
        };
        if cursor.current.is_empty() {
            cursor.current = cursor.next_run();
        }
        cursor
    }

    pub fn empty() -> Self {
        Self {
            ranges: None,
            parts: None,
            current: &[],
            rest: 0,
        }
    }

    pub fn chunk(&self) -> &[u8] {
        self.current
    }

    pub const fn remaining(&self) -> usize {
        self.rest
    }

    pub fn advance(&mut self, amount: usize) {
        let mut left = amount.min(self.rest);
        while left != 0 {
            left -= self.advance_run(left).len();
        }
    }

    fn next_run(&mut self) -> &'a [u8] {
        loop {
            if let Some((ranges, _)) = self.ranges.as_mut() {
                if let Some(bytes) = ranges.next() {
                    return bytes;
                }
                self.ranges = None;
            }
            let Some(parts) = self.parts.as_mut() else {
                return &[];
            };
            match parts {
                Parts::Plain(parts) => {
                    return match parts.next() {
                        Some(owner) => owner.as_ref(),
                        None => &[],
                    };
                }
                Parts::Ranged(parts, ranges) => match parts.next() {
                    Some(Part::Contiguous(owner)) => return owner.as_ref(),
                    Some(Part::Ranges(owner, _)) => {
                        self.ranges = Some((owner.iter::<true>(), *ranges))
                    }
                    None => return &[],
                },
            }
        }
    }

    fn advance_run(&mut self, cap: usize) -> &'a [u8] {
        let len = cap.min(self.current.len());
        let (bytes, suffix) = self.current.split_at(len);
        self.rest -= len;
        self.current = if suffix.is_empty() {
            self.next_run()
        } else {
            suffix
        };
        bytes
    }
}

impl<'a, R: Copy> Iterator for Cursor<'a, '_, R> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest == 0 {
            return None;
        }
        Some(self.advance_run(usize::MAX))
    }
}

impl<R: Copy> iter::FusedIterator for Cursor<'_, '_, R> {}

unsafe impl<'d, I: Copy, R: Copy> buffer::raw::Chunks for Data<'d, I, R> {
    type Cursor<'a>
        = Cursor<'a, 'd, R>
    where
        Self: 'a;

    fn len(&self) -> usize {
        Data::len(self).get()
    }

    fn chunks(&self) -> Self::Cursor<'_> {
        Cursor::new(self)
    }
}

unsafe impl<'a, R: Copy> buffer::raw::Scatter<'a> for Cursor<'a, '_, R> {
    fn remaining(&self) -> usize {
        self.rest
    }

    unsafe fn advance<const MAX: usize>(
        &mut self,
        cap: NonZero<usize>,
    ) -> buffer::raw::Chunk<'a, MAX> {
        let bytes = self.advance_run(cap.get());
        unsafe { buffer::raw::Chunk::new(bytes) }
    }
}

impl<'d, I: Copy, R: Copy> Data<'d, I, R> {
    /// # Safety
    /// Position is fresh or rebased within this unchanged owner; surviving ranges stay valid.
    /// Offset is below nonempty len, or zero for an empty owner.
    pub unsafe fn resume<'a>(
        &'a self,
        position: &mut scatter::raw::Position,
        offset: usize,
    ) -> Cursor<'a, 'd, R> {
        if offset < position.start {
            *position = scatter::raw::Position::new();
        }
        let mut parts = None;
        let (mut current, len) = match &self.state {
            State::Contiguous { owner, .. } => {
                *position = scatter::raw::Position::new();
                (Current::Contiguous(Some(owner.as_ref())), owner.len().get())
            }
            State::Ranges { owner, ranges } => {
                position.index = linked::raw::Index::NONE;
                if position.range == u32::MAX {
                    position.range = owner.first;
                    position.start = 0;
                }
                (
                    Current::Ranges(unsafe { owner.iter_from::<true>(position.range) }, *ranges),
                    owner.len.get(),
                )
            }
            State::Plain { root, key } => match unsafe { key.occupied() } {
                Occupied::Single(index) => {
                    position.index = index;
                    let owner = unsafe { root.get().nodes.value(index) };
                    (Current::Contiguous(Some(owner.as_ref())), owner.len().get())
                }
                Occupied::Multi(index) => {
                    let row = unsafe { root.get().rows.value(index) };
                    if position.index == linked::raw::Index::NONE {
                        position.index = row.links.head_raw();
                    }
                    let mut rest = unsafe { linked::Iter::new(&root.get().nodes, position.index) };
                    let Some(owner) = rest.next() else {
                        return Cursor::empty();
                    };
                    parts = Some(Parts::Plain(rest));
                    (
                        Current::Contiguous(Some(owner.as_ref())),
                        row.totals.len.get(),
                    )
                }
            },
            State::Ranged { root, key, ranges } => match unsafe { key.occupied() } {
                Occupied::Single(index) => {
                    position.index = index;
                    match unsafe { root.get().nodes.value(index) } {
                        Part::Contiguous(owner) => {
                            (Current::Contiguous(Some(owner.as_ref())), owner.len().get())
                        }
                        Part::Ranges(owner, _) => {
                            let index = if position.range == u32::MAX {
                                owner.first
                            } else {
                                position.range
                            };
                            (
                                Current::Ranges(unsafe { owner.iter_from::<true>(index) }, *ranges),
                                owner.len.get(),
                            )
                        }
                    }
                }
                Occupied::Multi(index) => {
                    let row = unsafe { root.get().rows.value(index) };
                    if position.index == linked::raw::Index::NONE {
                        position.index = row.links.head_raw();
                    }
                    let mut rest = unsafe { linked::Iter::new(&root.get().nodes, position.index) };
                    let Some(part) = rest.next() else {
                        return Cursor::empty();
                    };
                    let current = match part {
                        Part::Contiguous(owner) => Current::Contiguous(Some(owner.as_ref())),
                        Part::Ranges(owner, _) => {
                            let index = if position.range == u32::MAX {
                                owner.first
                            } else {
                                position.range
                            };
                            Current::Ranges(unsafe { owner.iter_from::<true>(index) }, *ranges)
                        }
                    };
                    parts = Some(Parts::Ranged(rest, *ranges));
                    (current, row.totals.len.get())
                }
            },
        };
        loop {
            let range = match &current {
                Current::Contiguous(_) => u32::MAX,
                Current::Ranges(ranges, _) => ranges.position(),
            };
            if let Some(bytes) = current.next() {
                let skip = offset - position.start;
                if skip < bytes.len() {
                    position.range = range;
                    return Cursor {
                        ranges: match current {
                            Current::Contiguous(_) => None,
                            Current::Ranges(ranges, proof) => Some((ranges, proof)),
                        },
                        parts,
                        current: unsafe {
                            buffer::raw::range(bytes.as_ptr(), skip, bytes.len() - skip)
                        },
                        rest: len - offset,
                    };
                }
                position.start += bytes.len();
            } else {
                let Some(rest) = parts.as_mut() else {
                    return Cursor::empty();
                };
                let (index, next) = match rest {
                    Parts::Ranged(rest, ranges) => {
                        let Some((index, part)) = rest.next_entry() else {
                            return Cursor::empty();
                        };
                        (index, Current::part(part, *ranges))
                    }
                    Parts::Plain(rest) => {
                        let Some((index, owner)) = rest.next_entry() else {
                            return Cursor::empty();
                        };
                        (index, Current::Contiguous(Some(owner.as_ref())))
                    }
                };
                position.index = index;
                current = next;
            }
        }
    }
}

pub struct View<'a, 'd, R: Copy = ()> {
    span: Span<'a, 'd, R>,
}

enum Span<'a, 'd, R: Copy> {
    Contiguous {
        owner: &'a NonEmpty<storage::Shared<resident::State<'d>>>,
        bytes: ops::Range<usize>,
    },
    Ranges {
        owner: &'a ranges::raw::Owned<'d>,
        index: u32,
        start: u32,
        end: u32,
        ranges: R,
    },
}

impl<'d, R: Copy> View<'_, 'd, R> {
    pub fn len(&self) -> usize {
        match &self.span {
            Span::Contiguous { bytes, .. } => bytes.end - bytes.start,
            Span::Ranges { start, end, .. } => (*end - *start) as usize,
        }
    }

    pub fn project(mut self, range: ops::Range<usize>) -> Option<Self> {
        if range.start > range.end || range.end > self.len() {
            return None;
        }
        match &mut self.span {
            Span::Contiguous { bytes, .. } => {
                bytes.end = bytes.start + range.end;
                bytes.start += range.start;
            }
            Span::Ranges { start, end, .. } => {
                *end = *start + range.end as u32;
                *start += range.start as u32;
            }
        }
        Some(self)
    }

    pub fn try_project(self) -> Result<Option<Part<'d, R>>, rc::Error> {
        Ok(Some(match self.span {
            Span::Contiguous { owner, bytes } => {
                if bytes.is_empty() {
                    return Ok(None);
                }
                let bytes = unsafe { owner.as_ref().get_unchecked(bytes) };
                let owner = buffer::View {
                    source: owner.as_inner(),
                    proof: bytes,
                }
                .try_clone()?;
                Part::Contiguous(unsafe { NonEmpty::assume(owner) })
            }
            Span::Ranges {
                owner,
                index,
                start,
                end,
                ranges,
            } => {
                if start == end {
                    return Ok(None);
                }
                Part::Ranges(
                    unsafe { owner.try_project(index, start as usize..end as usize) }?,
                    ranges,
                )
            }
        }))
    }
}

impl<R: Copy> AsRef<[u8]> for View<'_, '_, R> {
    fn as_ref(&self) -> &[u8] {
        match &self.span {
            Span::Contiguous { owner, bytes } => unsafe {
                owner.as_ref().get_unchecked(bytes.clone())
            },
            Span::Ranges {
                owner, start, end, ..
            } => unsafe {
                owner
                    .source()
                    .as_ref()
                    .get_unchecked(*start as usize..*end as usize)
            },
        }
    }
}

fn append_from<'d, R: Copy>(
    data: &mut Data<'d, (), R>,
    source: &mut Data<'d, (), R>,
) -> Result<(), assembly::Error> {
    let output = ptr::addr_of_mut!(data.state);
    match (&mut data.state, &mut source.state) {
        (
            State::Contiguous {
                owner: left,
                inline: (),
            },
            State::Contiguous {
                owner: right,
                inline: (),
            },
        ) => {
            let prior: Totals<()> = Totals::<()>::inline(left);
            let added: Totals<()> = Totals::<()>::inline(right);
            let total = prior.try_join(added).map_err(assembly::Error::Total)?;
            let root =
                Header::<storage::NonEmpty<storage::Shared<resident::State<'d>>>>::try_reserve(
                    1,
                    total.nodes,
                )
                .map_err(assembly::Error::Metadata)?;
            let key = unsafe { initial_pair(root.get(), left, right, total) };
            unsafe { ptr::write(output, State::Plain { root, key }) };
        }
        (
            State::Contiguous {
                owner: left,
                inline: (),
            },
            State::Ranges {
                owner: right,
                ranges,
            },
        ) => {
            let prior: Totals<NonZero<u32>> = Totals::<()>::inline(left).into();
            let added: Totals<NonZero<u32>> = Totals::<NonZero<u32>>::ranges(right);
            let total = prior.try_join(added).map_err(assembly::Error::Total)?;
            let root = Header::<Part<'d>, NonZero<u32>>::try_reserve(1, total.nodes)
                .map_err(assembly::Error::Metadata)?;
            let key = unsafe { initial_pair(root.get(), left, right, total) };
            unsafe {
                ptr::write(
                    output,
                    State::Ranged {
                        root,
                        key,
                        ranges: *ranges,
                    },
                )
            };
        }
        (
            State::Ranges {
                owner: left,
                ranges,
            },
            State::Contiguous {
                owner: right,
                inline: (),
            },
        ) => {
            let prior: Totals<NonZero<u32>> = Totals::<NonZero<u32>>::ranges(left);
            let added: Totals<NonZero<u32>> = Totals::<()>::inline(right).into();
            let total = prior.try_join(added).map_err(assembly::Error::Total)?;
            let root = Header::<Part<'d>, NonZero<u32>>::try_reserve(1, total.nodes)
                .map_err(assembly::Error::Metadata)?;
            let key = unsafe { initial_pair(root.get(), left, right, total) };
            unsafe {
                ptr::write(
                    output,
                    State::Ranged {
                        root,
                        key,
                        ranges: *ranges,
                    },
                )
            };
        }
        (
            State::Ranges {
                owner: left,
                ranges,
            },
            State::Ranges {
                owner: right,
                ranges: _,
            },
        ) => {
            let prior: Totals<NonZero<u32>> = Totals::<NonZero<u32>>::ranges(left);
            let added: Totals<NonZero<u32>> = Totals::<NonZero<u32>>::ranges(right);
            let total = prior.try_join(added).map_err(assembly::Error::Total)?;
            let root = Header::<Part<'d>, NonZero<u32>>::try_reserve(1, total.nodes)
                .map_err(assembly::Error::Metadata)?;
            let key = unsafe { initial_pair(root.get(), left, right, total) };
            unsafe {
                ptr::write(
                    output,
                    State::Ranged {
                        root,
                        key,
                        ranges: *ranges,
                    },
                )
            };
        }
        (
            State::Plain { root, key },
            State::Contiguous {
                owner: value,
                inline: (),
            },
        ) => {
            let old = unsafe { key.occupied() };
            let prior: Totals<()> = unsafe { root.get().totals(&old) };
            let added: Totals<()> = Totals::<()>::inline(value);
            let total = prior.try_join(added).map_err(assembly::Error::Total)?;
            unsafe { grow_inline::<_, _, _, false>(root, key, value, old, prior.nodes, total) }?;
        }
        (
            State::Contiguous {
                owner: value,
                inline: (),
            },
            State::Plain { root, key },
        ) => {
            let old = unsafe { key.occupied() };
            let prior: Totals<()> = unsafe { root.get().totals(&old) };
            let added: Totals<()> = Totals::<()>::inline(value);
            let total = added.try_join(prior).map_err(assembly::Error::Total)?;
            unsafe { grow_inline::<_, _, _, true>(root, key, value, old, prior.nodes, total) }?;
            let root = unsafe { ptr::read(root) };
            let key = unsafe { ptr::read(key) };
            unsafe { ptr::write(output, State::Plain { root, key }) };
        }
        (
            State::Plain { root, key },
            State::Ranges {
                owner: value,
                ranges,
            },
        ) => {
            let old = unsafe { key.occupied() };
            let prior: Totals<NonZero<u32>> = unsafe { root.get().totals(&old) }.into();
            let added: Totals<NonZero<u32>> = Totals::<NonZero<u32>>::ranges(value);
            let total = prior.try_join(added).map_err(assembly::Error::Total)?;
            let fresh =
                Header::<Part<'d>, NonZero<u32>>::try_reserve(prior.nodes.get(), total.nodes)
                    .map_err(assembly::Error::Metadata)?;
            let next = unsafe {
                promote_inline::<false>(fresh.get(), root, old, prior.nodes, value, total)
            };
            unsafe {
                ptr::write(
                    output,
                    State::Ranged {
                        root: fresh,
                        key: next,
                        ranges: *ranges,
                    },
                )
            };
        }
        (
            State::Ranges {
                owner: value,
                ranges,
            },
            State::Plain { root, key },
        ) => {
            let old = unsafe { key.occupied() };
            let prior: Totals<NonZero<u32>> = unsafe { root.get().totals(&old) }.into();
            let added: Totals<NonZero<u32>> = Totals::<NonZero<u32>>::ranges(value);
            let total = added.try_join(prior).map_err(assembly::Error::Total)?;
            let fresh = Header::<Part<'d>, NonZero<u32>>::try_reserve(1, total.nodes)
                .map_err(assembly::Error::Metadata)?;
            let next = unsafe {
                promote_inline::<true>(fresh.get(), root, old, prior.nodes, value, total)
            };
            unsafe {
                ptr::write(
                    output,
                    State::Ranged {
                        root: fresh,
                        key: next,
                        ranges: *ranges,
                    },
                )
            };
        }
        (
            State::Ranged {
                root,
                key,
                ranges: _,
            },
            State::Contiguous {
                owner: value,
                inline: (),
            },
        ) => {
            let old = unsafe { key.occupied() };
            let prior: Totals<NonZero<u32>> = unsafe { root.get().totals(&old) };
            let added: Totals<NonZero<u32>> = Totals::<()>::inline(value).into();
            let total = prior.try_join(added).map_err(assembly::Error::Total)?;
            unsafe { grow_inline::<_, _, _, false>(root, key, value, old, prior.nodes, total) }?;
        }
        (
            State::Contiguous {
                owner: value,
                inline: (),
            },
            State::Ranged { root, key, ranges },
        ) => {
            let old = unsafe { key.occupied() };
            let prior: Totals<NonZero<u32>> = unsafe { root.get().totals(&old) };
            let added: Totals<NonZero<u32>> = Totals::<()>::inline(value).into();
            let total = added.try_join(prior).map_err(assembly::Error::Total)?;
            unsafe { grow_inline::<_, _, _, true>(root, key, value, old, prior.nodes, total) }?;
            let root = unsafe { ptr::read(root) };
            let key = unsafe { ptr::read(key) };
            unsafe {
                ptr::write(
                    output,
                    State::Ranged {
                        root,
                        key,
                        ranges: *ranges,
                    },
                )
            };
        }
        (
            State::Ranged {
                root,
                key,
                ranges: _,
            },
            State::Ranges {
                owner: value,
                ranges: _,
            },
        ) => {
            let old = unsafe { key.occupied() };
            let prior: Totals<NonZero<u32>> = unsafe { root.get().totals(&old) };
            let added: Totals<NonZero<u32>> = Totals::<NonZero<u32>>::ranges(value);
            let total = prior.try_join(added).map_err(assembly::Error::Total)?;
            unsafe { grow_inline::<_, _, _, false>(root, key, value, old, prior.nodes, total) }?;
        }
        (
            State::Ranges {
                owner: value,
                ranges,
            },
            State::Ranged {
                root,
                key,
                ranges: _,
            },
        ) => {
            let old = unsafe { key.occupied() };
            let prior: Totals<NonZero<u32>> = unsafe { root.get().totals(&old) };
            let added: Totals<NonZero<u32>> = Totals::<NonZero<u32>>::ranges(value);
            let total = added.try_join(prior).map_err(assembly::Error::Total)?;
            unsafe { grow_inline::<_, _, _, true>(root, key, value, old, prior.nodes, total) }?;
            let root = unsafe { ptr::read(root) };
            let key = unsafe { ptr::read(key) };
            unsafe {
                ptr::write(
                    output,
                    State::Ranged {
                        root,
                        key,
                        ranges: *ranges,
                    },
                )
            };
        }
        (
            State::Plain {
                root: leftroot,
                key: left_key,
            },
            State::Plain {
                root: rightptr,
                key: rightkey,
            },
        ) => {
            let left = unsafe { left_key.occupied() };
            let right = unsafe { rightkey.occupied() };
            let prior = unsafe { leftroot.get().totals(&left) };
            let added = unsafe { rightptr.get().totals(&right) };
            let total = prior.try_join(added).map_err(assembly::Error::Total)?;
            unsafe {
                grow_pair(
                    leftroot,
                    left_key,
                    rightptr,
                    rightkey,
                    left,
                    right,
                    (prior.nodes, added.nodes),
                    total,
                )
            }?;
        }
        (
            State::Ranged {
                root: leftroot,
                key: left_key,
                ranges: _,
            },
            State::Ranged {
                root: rightptr,
                key: rightkey,
                ranges: _,
            },
        ) => {
            let left = unsafe { left_key.occupied() };
            let right = unsafe { rightkey.occupied() };
            let prior = unsafe { leftroot.get().totals(&left) };
            let added = unsafe { rightptr.get().totals(&right) };
            let total = prior.try_join(added).map_err(assembly::Error::Total)?;
            unsafe {
                grow_pair(
                    leftroot,
                    left_key,
                    rightptr,
                    rightkey,
                    left,
                    right,
                    (prior.nodes, added.nodes),
                    total,
                )
            }?;
        }
        (
            State::Ranged {
                root,
                key,
                ranges: _,
            },
            State::Plain {
                root: origin,
                key: otherkey,
            },
        ) => {
            let left = unsafe { key.occupied() };
            let right = unsafe { otherkey.occupied() };
            let prior = unsafe { root.get().totals(&left) };
            let added: Totals<NonZero<u32>> = unsafe { origin.get().totals(&right) }.into();
            let total = prior.try_join(added).map_err(assembly::Error::Total)?;
            unsafe {
                grow_converted::<false>(
                    root,
                    key,
                    origin,
                    left,
                    right,
                    (prior.nodes, added.nodes),
                    total,
                )
            }?;
        }
        (
            State::Plain {
                root: origin,
                key: otherkey,
            },
            State::Ranged { root, key, ranges },
        ) => {
            let left = unsafe { key.occupied() };
            let right = unsafe { otherkey.occupied() };
            let prior = unsafe { root.get().totals(&left) };
            let added: Totals<NonZero<u32>> = unsafe { origin.get().totals(&right) }.into();
            let total = added.try_join(prior).map_err(assembly::Error::Total)?;
            unsafe {
                grow_converted::<true>(
                    root,
                    key,
                    origin,
                    left,
                    right,
                    (prior.nodes, added.nodes),
                    total,
                )
            }?;
            let root = unsafe { ptr::read(root) };
            let key = unsafe { ptr::read(key) };
            unsafe {
                ptr::write(
                    output,
                    State::Ranged {
                        root,
                        key,
                        ranges: *ranges,
                    },
                )
            };
        }
    }
    Ok(())
}

unsafe fn join_from<'d, I: Copy, J: Copy>(
    data: &mut Data<'d, I, Infallible>,
    source: &mut Data<'d, J, Infallible>,
    root: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
) -> Result<(), segments::Error> {
    let target = ptr::addr_of_mut!(data.state);
    match &mut data.state {
        State::Plain { key, .. } => return unsafe { append_input::<0, J>(root, key, source) },
        State::Contiguous { owner: left, .. } => match &mut source.state {
            State::Plain {
                root: input,
                key: incoming,
            } => {
                let right = unsafe { incoming.occupied() };
                let total = Totals::<()>::inline(left).try_join(unsafe { root.totals(&right) })?;
                let row = match &right {
                    Occupied::Multi(index) => Some(*index),
                    Occupied::Single(_) => None,
                };
                admit::<_, _, 1>(root, [capacity::Count::new(1)], row, total.nodes)?;
                let index = unsafe {
                    linked::raw::Vacant::insert_one(&root.nodes, ptr::read(left)).into_index()
                };
                let links = unsafe { ends::Exclusive::from_ends(index, index) };
                unsafe {
                    append_links::<_, _, true>(root, incoming, Some(&right), links, total, row);
                }
                let output = State::Plain {
                    root: unsafe { ptr::read(input) },
                    key: unsafe { ptr::read(incoming) },
                };
                unsafe { ptr::write(target, output) };
            }
            State::Contiguous { owner: right, .. } => {
                let total = Totals::<()>::inline(left).try_join(Totals::<()>::inline(right))?;
                admit::<_, _, 1>(root, [capacity::Count::new(2)], None, total.nodes)?;
                let edge = root.try_hold().map_err(segments::Error::Retain)?;
                let key = unsafe { initial_pair(root, left, right, total) };
                unsafe { ptr::write(target, State::Plain { root: edge, key }) };
            }
            State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match *ranges {},
        },
        State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match *ranges {},
    }
    Ok(())
}

impl<'a, 'd, I: Copy, R: Copy> IntoIterator for &'a Data<'d, I, R> {
    type Item = &'a [u8];
    type IntoIter = Iter<'a, 'd, I, R>;

    fn into_iter(self) -> Self::IntoIter {
        let (node, range) = match &self.state {
            State::Contiguous { .. } => (ptr::null(), 0),
            State::Ranges { owner, .. } => (ptr::null(), owner.first),
            State::Plain { root, key } => {
                let index = match unsafe { key.occupied() } {
                    Occupied::Single(index) => index,
                    Occupied::Multi(index) => {
                        unsafe { root.get().rows.value(index) }.links.head_raw()
                    }
                };
                (
                    ptr::from_ref(unsafe { root.get().nodes.slot(index.raw()) }).cast(),
                    0,
                )
            }
            State::Ranged { root, key, .. } => {
                let index = match unsafe { key.occupied() } {
                    Occupied::Single(index) => index,
                    Occupied::Multi(index) => {
                        unsafe { root.get().rows.value(index) }.links.head_raw()
                    }
                };
                let node = unsafe { root.get().nodes.slot(index.raw()) };
                let range = Iter::<I, R>::first_range(unsafe { &*node.value_ptr() });
                (ptr::from_ref(node).cast(), range)
            }
        };
        Iter {
            source: self,
            node,
            range,
        }
    }
}

impl<'a, 'd, R: Copy> View<'a, 'd, R> {
    pub fn new<I: Copy>(source: &'a mut Data<'d, I, R>, mut index: usize) -> Option<Self> {
        let span = match &source.state {
            State::Contiguous { owner, .. } => {
                if index != 0 {
                    return None;
                }
                Span::Contiguous {
                    owner,
                    bytes: 0..owner.len().get(),
                }
            }
            State::Ranges { owner, ranges } => {
                if index >= owner.count().get() as usize {
                    return None;
                }
                let index = owner.first + index as u32;
                let (start, end) = unsafe { owner.span(index) };
                Span::Ranges {
                    owner,
                    index,
                    start,
                    end,
                    ranges: *ranges,
                }
            }
            State::Plain { root, key } => {
                let mut nodes = unsafe {
                    linked::Iter::new(&root.get().nodes, head(root.get(), &key.occupied()))
                };
                loop {
                    let owner = nodes.next()?;
                    if index == 0 {
                        break Span::Contiguous {
                            owner,
                            bytes: 0..owner.len().get(),
                        };
                    }
                    index -= 1;
                }
            }
            State::Ranged { root, key, ranges } => {
                let mut nodes = unsafe {
                    linked::Iter::new(&root.get().nodes, head(root.get(), &key.occupied()))
                };
                loop {
                    let part = nodes.next()?;
                    let count = part.count().get() as usize;
                    if index < count {
                        break match part {
                            Part::Contiguous(owner) => Span::Contiguous {
                                owner,
                                bytes: 0..owner.len().get(),
                            },
                            Part::Ranges(owner, _) => {
                                let index = owner.first + index as u32;
                                let (start, end) = unsafe { owner.span(index) };
                                Span::Ranges {
                                    owner,
                                    index,
                                    start,
                                    end,
                                    ranges: *ranges,
                                }
                            }
                        };
                    }
                    index -= count;
                }
            }
        };
        Some(Self { span })
    }
}

impl Key {
    /// # Safety
    /// Both keys exclusively own disjoint partitions in this root; no node loans remain.
    pub unsafe fn try_join<'d>(
        &mut self,
        pool: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
        source: &mut Key,
    ) -> Result<(), segments::Error> {
        let target = self;
        let Some(right) = source.state() else {
            return Ok(());
        };
        let Some(left) = target.state() else {
            swap(target, source);
            return Ok(());
        };
        let total = unsafe { pool.totals(&left) }.try_join(unsafe { pool.totals(&right) })?;
        unsafe { append::<_, _, 0, 0>(pool, target, Some(left), right, [], [], total) }?;
        *source = Key::EMPTY;
        Ok(())
    }
}

impl Key {
    /// # Safety
    /// target and source's pooled key are sole, disjoint, and unborrowed.
    /// N is zero for the same root and one for a distinct source root.
    pub unsafe fn try_append<'d, const N: usize, I: Copy>(
        &mut self,
        root: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
        source: Data<'d, I, Infallible>,
    ) -> Result<(), Rejected<Data<'d, I, Infallible>, segments::Error>> {
        let target = self;
        let mut source = ManuallyDrop::new(source);
        match unsafe { append_input::<N, I>(root, target, &mut source) } {
            Ok(()) => Ok(()),
            Err(error) => Err(Rejected::new(ManuallyDrop::into_inner(source), error)),
        }
    }
}

impl Key {
    /// # Safety
    /// key exclusively owns its live partition in this root; no node loans remain.
    pub unsafe fn try_insert<'d>(
        &mut self,
        pool: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
        owner: storage::NonEmpty<storage::Shared<resident::State<'d>>>,
    ) -> Result<
        (),
        Rejected<storage::NonEmpty<storage::Shared<resident::State<'d>>>, segments::Error>,
    > {
        let key = self;
        let mut owner = ManuallyDrop::new(owner);
        match unsafe { insert_node(pool, key, &mut owner) } {
            Ok(()) => Ok(()),
            Err(error) => Err(Rejected::new(ManuallyDrop::into_inner(owner), error)),
        }
    }
}

impl Key {
    /// # Safety
    /// key solely owns this root's partition and no node loans remain.
    pub unsafe fn try_take<'d>(
        &mut self,
        pool: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
        amount: usize,
    ) -> Result<Option<Data<'d, (), Infallible>>, segments::Error> {
        let key = self;
        let whole = unsafe { pool.len(key) };
        consume::Error::check(amount, whole).map_err(segments::Error::Boundary)?;
        let Some(amount) = NonZero::new(amount) else {
            return Ok(None);
        };
        if amount.get() == whole {
            let state = match unsafe { key.occupied() } {
                Occupied::Single(index) => {
                    let owner = unsafe { pool.nodes.take::<_, true>(index) };
                    *key = Key::EMPTY;
                    State::Contiguous { owner, inline: () }
                }
                Occupied::Multi(_) => {
                    let root = pool.try_hold().map_err(segments::Error::Retain)?;
                    let key = replace(key, Key::EMPTY);
                    State::Plain { root, key }
                }
            };
            return Ok(Some(Data { state }));
        }
        let (selected, []) = unsafe { select_plain::<0>(pool, key, amount) };
        let cut = match &selected.boundary {
            Some(boundary) => {
                let owner = unsafe { &mut *boundary.source };
                let edge = buffer::raw::Retain::try_retain(owner.as_inner().owner())
                    .map_err(segments::Error::Retain)?;
                Some((owner, edge, boundary.amount))
            }
            None => None,
        };
        if selected.prefix.nodes.get() == 1 {
            let owner = match cut {
                Some((owner, edge, amount)) => unsafe { owner.split(amount, edge) },
                None => unsafe { pool.nodes.take::<_, true>(selected.first) },
            };
            unsafe {
                suffix(
                    pool,
                    key,
                    selected.next,
                    selected.rest,
                    selected.prefix.len.get(),
                    selected.prefix.resident - selected.edge_mem,
                    None,
                )
            };
            return Ok(Some(Data {
                state: State::Contiguous { owner, inline: () },
            }));
        }
        let root = pool.try_hold().map_err(segments::Error::Retain)?;
        pool.nodes
            .check(capacity::Count::new(u32::from(cut.is_some())))
            .map_err(segments::Error::SegmentCapacity)?;
        let donor = if selected.rest.get() == 1 {
            match unsafe { key.occupied() } {
                Occupied::Multi(index) => Some(index),
                _ => None,
            }
        } else {
            None
        };
        if donor.is_none() {
            pool.rows
                .check(capacity::Count::new(1))
                .map_err(segments::Error::ChainCapacity)?;
        }
        let split = match cut {
            Some((owner, frontier, amount)) => {
                let owner = unsafe { owner.split(amount, frontier) };
                unsafe { linked::raw::Vacant::insert_one(&pool.nodes, owner).into_index() }
            }
            None => linked::raw::Index::NONE,
        };
        unsafe {
            suffix(
                pool,
                key,
                selected.next,
                selected.rest,
                selected.prefix.len.get(),
                selected.prefix.resident - selected.edge_mem,
                donor,
            );
            pool.nodes.set_next(selected.last, split);
        }
        let tail = if split == linked::raw::Index::NONE {
            selected.last
        } else {
            split
        };
        let links = unsafe { ends::Exclusive::from_ends(selected.first, tail) };
        let key = unsafe { publish_key(pool, links, selected.prefix, donor) };
        Ok(Some(Data {
            state: State::Plain { root, key },
        }))
    }
}

impl Key {
    /// # Safety
    /// key is the sole unchanged partition and whole is its exact length.
    /// output.len() <= whole; output does not overlap the retained source bytes.
    pub unsafe fn copy_prefix<'d>(
        &mut self,
        pool: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
        output: &mut [u8],
        whole: usize,
    ) {
        let key = self;
        let Some(amount) = NonZero::new(output.len()) else {
            return;
        };
        let original = unsafe { key.occupied() };
        if amount.get() == whole {
            unsafe { copy_whole(pool, key, original, output.as_mut_ptr()) };
            return;
        }
        match original {
            Occupied::Single(index) => {
                let owner = unsafe { &mut *pool.nodes.value_ptr(index) };
                unsafe {
                    ptr::copy_nonoverlapping(
                        owner.as_ref().as_ptr(),
                        output.as_mut_ptr(),
                        amount.get(),
                    );
                }
                unsafe { owner.consume(amount) };
            }
            Occupied::Multi(index) => {
                let row = unsafe { pool.rows.value(index) };
                let first = row.links.head_raw();
                let before = row.totals.nodes;
                let mut next = first;
                let mut last = linked::raw::Index::NONE;
                let mut taken = 0;
                let mut retained = 0;
                let mut left = amount;
                let boundary = loop {
                    let owner = unsafe { pool.nodes.value(next) };
                    let len = owner.len().get();
                    let used = left.get().min(len);
                    unsafe {
                        ptr::copy_nonoverlapping(
                            owner.as_ref().as_ptr(),
                            output.as_mut_ptr().add(amount.get() - left.get()),
                            used,
                        );
                    }
                    if left.get() < len {
                        break Some(left);
                    }
                    taken += 1;
                    retained += buffer::Residency::resident(owner);
                    last = next;
                    next = unsafe { pool.nodes.next(next) };
                    match NonZero::new(left.get() - len) {
                        Some(rest) => left = rest,
                        None => break None,
                    }
                };
                if let Some(boundary) = boundary {
                    unsafe { (&mut *pool.nodes.value_ptr(next)).consume(boundary) };
                }
                let rest = unsafe { NonZero::new_unchecked(before.get() - taken) };
                unsafe { suffix(pool, key, next, rest, amount.get(), retained, None) };
                unsafe { retire_prefix(&pool.nodes, first, last, taken) };
            }
        }
    }
}

impl Key {
    /// # Safety
    /// key is the sole unchanged partition, whole is its exact length, and amount <= whole.
    pub unsafe fn consume<'d>(
        &mut self,
        pool: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
        amount: NonZero<usize>,
        whole: usize,
    ) {
        let key = self;
        match unsafe { key.occupied() } {
            Occupied::Single(index) => {
                if amount.get() == whole {
                    unsafe { clear::<false, _, _>(pool, index) };
                    *key = Key::EMPTY;
                } else {
                    unsafe { (&mut *pool.nodes.value_ptr(index)).consume(amount) };
                }
            }
            Occupied::Multi(index) => {
                if amount.get() == whole {
                    unsafe { clear::<true, _, _>(pool, index) };
                    *key = Key::EMPTY;
                } else {
                    let (selected, []) = unsafe { select_plain::<0>(pool, key, amount) };
                    unsafe { discard_plain(pool, key, selected) };
                }
            }
        }
    }
}

impl Key {
    /// # Safety
    /// key solely owns this root's partition, with no outstanding node loans.
    pub unsafe fn pop<'d>(
        &mut self,
        pool: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
    ) -> Option<storage::NonEmpty<storage::Shared<resident::State<'d>>>> {
        let key = self;
        let original = key.state()?;
        let head = match original {
            Occupied::Single(index) => {
                *key = Key::EMPTY;
                index
            }
            Occupied::Multi(index) => {
                let row = unsafe { &mut *pool.rows.value_ptr(index) };
                let head = row.links.head_raw();
                if row.totals.nodes.get() == 2 {
                    *key = Key::single(row.links.tail_raw());
                    drop(unsafe { linked::raw::Live::detached(&pool.rows, index) });
                } else {
                    let owner = unsafe { pool.nodes.value(head) };
                    unsafe {
                        row.remove_front(
                            pool.nodes.next(head),
                            owner.len().get(),
                            buffer::Residency::resident(owner),
                        )
                    };
                }
                head
            }
        };
        Some(unsafe { pool.nodes.take::<_, true>(head) })
    }
}

impl Key {
    /// # Safety
    /// Keys are sole and disjoint in distinct roots; 0 < amount <= whole, the exact source length.
    /// EDGE is zero for a retained root or one for an empty target and disjoint uninitialized edge.
    pub unsafe fn try_move<'d, const EDGE: usize>(
        &mut self,
        pool: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
        input: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
        source: &mut Key,
        amount: NonZero<usize>,
        whole: usize,
        slot: [&mut MaybeUninit<
            mem::raw::Owner<Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>>,
        >; EDGE],
    ) -> Result<(), segments::Error> {
        let target = self;
        let left = target.state();
        if amount.get() == whole {
            let right = unsafe { source.occupied() };
            let added = unsafe { input.totals(&right) };
            let total = match &left {
                None => added,
                Some(left) => unsafe { pool.totals(left) }.try_join(added)?,
            };
            unsafe {
                append::<_, _, 1, EDGE>(
                    pool,
                    target,
                    left,
                    right,
                    [(input, capacity::Count::new(added.nodes.get()))],
                    slot,
                    total,
                )
            }?;
            *source = Key::EMPTY;
            return Ok(());
        }
        let (selected, []) = unsafe { select_plain::<0>(input, source, amount) };
        let cut = match &selected.boundary {
            None => None,
            Some(boundary) => {
                let owner = unsafe { &mut *boundary.source };
                let edge = buffer::raw::Retain::try_retain(owner.as_inner().owner())
                    .map_err(segments::Error::Retain)?;
                Some((owner, edge, boundary.amount))
            }
        };
        let total = match &left {
            None => selected.prefix,
            Some(left) => unsafe { pool.totals(left) }.try_join(selected.prefix)?,
        };
        pool.nodes
            .check(capacity::Count::new(selected.prefix.nodes.get()))
            .map_err(segments::Error::SegmentCapacity)?;
        let donor = match left {
            Some(Occupied::Multi(index)) => Some(index),
            _ => None,
        };
        if total.nodes.get() > 1 && donor.is_none() {
            pool.rows
                .check(capacity::Count::new(1))
                .map_err(segments::Error::ChainCapacity)?;
        }
        if const { EDGE != 0 } {
            slot[0].write(pool.try_hold().map_err(segments::Error::Retain)?);
        }
        let split = match cut {
            None => linked::raw::Index::NONE,
            Some((owner, edge, amount)) => unsafe {
                let value = owner.split(amount, edge);
                linked::raw::Vacant::insert_one(&pool.nodes, value).into_index()
            },
        };
        let moved = unsafe { take_plain_foreign(input, source, pool, &selected, split) };
        unsafe { append_links::<_, _, false>(pool, target, left.as_ref(), moved, total, donor) };
        Ok(())
    }
}

impl Key {
    /// # Safety
    /// key solely owns this unborrowed partition; root remains live through its return.
    /// Afterward the consumed key may only be overwritten or dropped.
    pub unsafe fn clear<T, L>(&self, root: &Header<T, L>) {
        match self.state() {
            None => {}
            Some(Occupied::Single(index)) => unsafe { clear::<false, _, _>(root, index) },
            Some(Occupied::Multi(index)) => unsafe { clear::<true, _, _>(root, index) },
        }
    }
}

impl Key {
    /// # Safety
    /// key is nonempty, sole in root, with no outstanding node or byte loans.
    pub unsafe fn into_data<'d>(
        self,
        root: mem::raw::Owner<Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>>,
    ) -> Data<'d, Infallible, Infallible> {
        Data {
            state: State::Plain { root, key: self },
        }
    }
}

impl<'a, 'd> Cursor<'a, 'd, Infallible> {
    /// # Safety
    /// key belongs to this live root; its nodes and bytes remain borrowed.
    pub unsafe fn from_key(
        root: &'a Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
        key: &'a Key,
    ) -> Self {
        match key.state() {
            None => Self::empty(),
            Some(key) => unsafe { Self::plain(root, key) },
        }
    }
}

impl<'d, R: Copy> Data<'d, (), R> {
    pub fn try_extend(
        target: &mut Option<Data<'d, (), R>>,
        source: Data<'d, (), R>,
    ) -> Result<(), Rejected<Data<'d, (), R>, assembly::Error>> {
        match target {
            Some(target) => {
                let mut source = ManuallyDrop::new(source);
                match append_from(target, &mut source) {
                    Ok(()) => Ok(()),
                    Err(error) => Err(Rejected::new(ManuallyDrop::into_inner(source), error)),
                }
            }
            None => {
                *target = Some(source);
                Ok(())
            }
        }
    }
}

impl<'d, I: Copy> Data<'d, I, Infallible> {
    /// # Safety
    /// Both values and sole disjoint keys belong to root; no node or byte loans remain.
    pub unsafe fn try_join<J: Copy + mem::raw::Convert<I>>(
        target: &mut Option<Data<'d, I, Infallible>>,
        source: Data<'d, J, Infallible>,
        root: &Header<storage::NonEmpty<storage::Shared<resident::State<'d>>>>,
    ) -> Result<(), Rejected<Data<'d, J, Infallible>, segments::Error>> {
        let Some(target) = target else {
            let source = ManuallyDrop::new(source);
            let state = match unsafe { ptr::read(&source.state) } {
                State::Contiguous { owner, inline } => State::Contiguous {
                    owner,
                    inline: mem::raw::Convert::into(inline),
                },
                State::Plain { root, key } => State::Plain { root, key },
                State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match ranges {},
            };
            *target = Some(Data { state });
            return Ok(());
        };
        let mut source = ManuallyDrop::new(source);
        match unsafe { join_from(target, &mut source, root) } {
            Ok(()) => Ok(()),
            Err(error) => Err(Rejected::new(ManuallyDrop::into_inner(source), error)),
        }
    }
}

impl<'d> Data<'d> {
    /// # Safety
    /// page contains at least one admitted range. Its bytes and source remain unchanged.
    pub unsafe fn try_page<'a, N: buffer::raw::Length, E>(
        source: &mut Option<Data<'d>>,
        page: hold::raw::Set<'a, &mut storage::Owned, N>,
    ) -> Result<
        buffer::raw::Input<
            (
                Option<Data<'d>>,
                base::Either<
                    storage::NonEmpty<storage::Shared<resident::State<'d>>>,
                    buffer::raw::Input<mem::raw::Owner<ranges::raw::Header<'d>>, &'a [(N, N)]>,
                >,
            ),
            (NonZero<usize>, NonZero<u32>, NonZero<u32>),
        >,
        E,
    >
    where
        E: From<alloc::Error> + From<assembly::Error>,
    {
        let (page, spans, len) = page.into_parts();
        let len = unsafe { NonZero::new_unchecked(len) };
        // SAFETY: this nonempty Set admitted the complete u32 range count.
        let logical = unsafe { NonZero::new_unchecked(spans.len() as u32) };
        let last = if logical.get() == 1 {
            // SAFETY: the Set admitted this sole nonempty range.
            let &(start, end) = unsafe { &*spans.as_ptr() };
            let mut owner = storage::Shared::<resident::State<'_>>::from(take(page).freeze());
            buffer::raw::Store::project(unsafe {
                buffer::raw::Input::from_parts(&mut owner, start.into_usize()..end.into_usize())
            });
            base::Either::Left(unsafe { storage::NonEmpty::assume(owner) })
        } else {
            let owner = ranges::raw::Header::try_freeze(page)?;
            // SAFETY: freezing preserves this Set's origin and every admitted range.
            base::Either::Right(unsafe { buffer::raw::Input::from_parts(owner, spans) })
        };
        let prior: Totals<NonZero<u32>> = match source.as_ref() {
            None => {
                // SAFETY: this nonempty Set admitted its positive exact byte sum.
                let proof = (len, logical, NonZero::<u32>::MIN);
                // SAFETY: only the final page contributes to these admitted totals.
                return Ok(unsafe { buffer::raw::Input::from_parts((None, last), proof) });
            }
            Some(source) => match &source.state {
                State::Contiguous { owner, .. } => Totals::<()>::inline(owner).into(),
                State::Ranges { owner, .. } => Totals::ranges(owner),
                State::Plain { root, key } => unsafe { root.get().totals(&key.occupied()) }.into(),
                State::Ranged { root, key, .. } => unsafe { root.get().totals(&key.occupied()) },
            },
        };
        let resident = match &last {
            base::Either::Left(owner) => buffer::Residency::resident(owner),
            base::Either::Right(input) => buffer::Residency::resident(input.source.get().source()),
        };
        let added = Totals {
            nodes: NonZero::<u32>::MIN,
            logical,
            len,
            resident,
        };
        let total = prior.try_join(added).map_err(assembly::Error::Total)?;
        // SAFETY: the nonempty page contributes positive bytes to this checked sum.
        let proof = (total.len, total.logical, total.nodes);
        let source = (source.take(), last);
        // SAFETY: this exact source tuple retains the admitted total and range origins.
        Ok(unsafe { buffer::raw::Input::from_parts(source, proof) })
    }
}

impl<'d> Data<'d, (), Infallible> {
    /// # Safety
    /// offset is strictly below this unchanged source's length. Every target sum
    /// fits the original outstanding admission.
    pub unsafe fn pop_prefix<const N: usize>(
        source: &mut Self,
        offset: &mut usize,
        mut targets: [&mut Charge; N],
    ) -> (usize, usize) {
        let mut released = (0, 0);
        loop {
            let state = ptr::addr_of_mut!(source.state);
            let (len, resident) = match &mut source.state {
                State::Contiguous { .. } => return released,
                State::Plain { root, key } => match unsafe { key.occupied() } {
                    Occupied::Single(_) => return released,
                    Occupied::Multi(index) => {
                        let input = root.get();
                        let row = unsafe { input.rows.value(index) };
                        let head = row.links.head_raw();
                        let len = unsafe { input.nodes.value(head) }.len().get();
                        if len > *offset {
                            return released;
                        }
                        *offset -= len;
                        let resident = unsafe { pop_plain(ptr::from_mut(root), state, index, len) };
                        (len, resident)
                    }
                },
                State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match *ranges {},
            };
            if N != 0 && resident != 0 {
                for target in &mut targets {
                    add_charge(target, len, resident, 1);
                }
            }
            released.0 += resident;
            released.1 += 1;
        }
    }
}

impl<'d, R: Copy> Data<'d, (), R> {
    /// # Safety
    /// len is this unchanged Data's first-span length, or zero if empty.
    /// Every target sum fits the original outstanding admission.
    pub unsafe fn pop_front<const N: usize>(
        source: &mut Option<Self>,
        len: usize,
        targets: [&mut Charge; N],
    ) -> usize {
        let output = ptr::from_mut(source);
        let Some(source) = source.as_mut() else {
            return 0;
        };
        let state = ptr::addr_of_mut!(source.state);
        let resident = match &mut source.state {
            State::Contiguous { owner, .. } => {
                let resident = buffer::Residency::resident(owner);
                unsafe {
                    ptr::drop_in_place(source);
                    ptr::write(output, None);
                }
                resident
            }
            State::Ranges { owner, .. } => {
                if owner.pop_front().is_continue() {
                    if N != 0 && owner.resident() != 0 {
                        for target in targets {
                            add_charge(target, len, 0, 0);
                        }
                    }
                    return 0;
                }
                let resident = owner.resident();
                unsafe {
                    ptr::drop_in_place(source);
                    ptr::write(output, None);
                }
                resident
            }
            State::Plain { root, key } => match unsafe { key.occupied() } {
                Occupied::Single(index) => {
                    let input = root.get();
                    let stored = unsafe { input.nodes.value(index) };
                    let resident = buffer::Residency::resident(stored);
                    let _owner = unsafe { ptr::read(stored.as_inner().owner()) };
                    drop(unsafe { linked::raw::Vacant::detached(&input.nodes, index) });
                    let _root = unsafe { ptr::read(root) };
                    unsafe { ptr::write(output, None) };
                    resident
                }
                Occupied::Multi(index) => unsafe {
                    pop_plain(ptr::from_mut(root), state, index, len)
                },
            },
            State::Ranged { root, key, ranges } => {
                let ranges = *ranges;
                let input = unsafe { &*ptr::from_ref(root.get()) };
                let (head, row) = match unsafe { key.occupied() } {
                    Occupied::Single(index) => (index, None),
                    Occupied::Multi(index) => {
                        let head = unsafe { input.rows.value(index) }.links.head_raw();
                        (head, Some(index))
                    }
                };
                let resident = match unsafe { &mut *input.nodes.value_ptr(head) } {
                    Part::Contiguous(owner) => {
                        let resident = buffer::Residency::resident(owner);
                        let _owner = unsafe { ptr::read(owner.as_inner().owner()) };
                        unsafe { retire_ranged(root, output, row, head, len, resident, ranges) };
                        resident
                    }
                    Part::Ranges(owner, _) => {
                        if owner.pop_front().is_continue() {
                            let resident = if N == 0 { 0 } else { owner.resident() };
                            match row {
                                None => {
                                    let original = unsafe { ptr::read(root) };
                                    drop(unsafe { write_node(input, head, output, ranges) });
                                    drop(original);
                                }
                                Some(index) => {
                                    let row = unsafe { &mut *input.rows.value_ptr(index) };
                                    row.totals.logical = unsafe {
                                        NonZero::new_unchecked(row.totals.logical.get() - 1)
                                    };
                                    row.totals.len = unsafe {
                                        NonZero::new_unchecked(row.totals.len.get() - len)
                                    };
                                }
                            }
                            if resident != 0 {
                                for target in targets {
                                    add_charge(target, len, 0, 0);
                                }
                            }
                            return 0;
                        }
                        let resident = owner.resident();
                        let _owner = unsafe { ptr::read(&owner.owner) };
                        unsafe { retire_ranged(root, output, row, head, len, resident, ranges) };
                        resident
                    }
                };
                resident
            }
        };
        if N != 0 && resident != 0 {
            for target in targets {
                add_charge(target, len, resident, 1);
            }
        }
        resident
    }
}

impl<'d, I: Copy, R: Copy> Data<'d, I, R> {
    /// # Safety
    /// Every component sum fits the original outstanding admission.
    pub unsafe fn release(source: slot::Occupied<'_, Self>, total: &mut Charge) {
        let mut place = source.into_uninit();
        let source = unsafe { place.get_mut().assume_init_mut() };
        match &mut source.state {
            State::Contiguous { owner, .. } => {
                Group::<()>::Contiguous(owner).charge(total);
                unsafe { ptr::drop_in_place(owner) };
            }
            State::Ranges { owner, ranges } => {
                Group::Ranges(owner, *ranges).charge(total);
                unsafe { ptr::drop_in_place(owner) };
            }
            State::Plain { root, key } => unsafe { release_key(root, key, total) },
            State::Ranged { root, key, .. } => unsafe { release_key(root, key, total) },
        }
    }
}

impl<'d, R: Copy> Part<'d, R> {
    pub fn next<I: Copy>(input: &mut Option<Data<'d, I, R>>) -> Option<Part<'d, R>> {
        let source = ptr::from_mut(input);
        let input = input.as_mut()?;
        let part = match &mut input.state {
            State::Contiguous { owner, .. } => {
                let owner = unsafe { ptr::read(owner) };
                unsafe { ptr::write(source, None) };
                Part::Contiguous(owner)
            }
            State::Ranges { owner, ranges } => {
                let owner = unsafe { ptr::read(owner) };
                let ranges = *ranges;
                unsafe { ptr::write(source, None) };
                Part::Ranges(owner, ranges)
            }
            State::Plain { root, key } => {
                let input = root.get();
                let owner = match unsafe { key.occupied() } {
                    Occupied::Single(index) => {
                        let owner = unsafe { input.nodes.take::<_, true>(index) };
                        let original = unsafe { ptr::read(root) };
                        unsafe { ptr::write(source, None) };
                        drop(original);
                        owner
                    }
                    Occupied::Multi(index) => {
                        let row = unsafe { &mut *input.rows.value_ptr(index) };
                        let head = row.links.head_raw();
                        let next = unsafe { input.nodes.next(head) };
                        let owner = unsafe { input.nodes.take::<_, true>(head) };
                        if row.totals.nodes.get() == 2 {
                            drop(unsafe { linked::raw::Live::detached(&input.rows, index) });
                            *key = Key::single(next);
                        } else {
                            unsafe {
                                row.remove_front(
                                    next,
                                    owner.len().get(),
                                    buffer::Residency::resident(&owner),
                                )
                            };
                        }
                        owner
                    }
                };
                Part::Contiguous(owner)
            }
            State::Ranged { root, key, ranges } => {
                let proof = *ranges;
                let input = root.get();
                let part = match unsafe { key.occupied() } {
                    Occupied::Single(index) => {
                        let part = unsafe { input.nodes.take::<_, true>(index) };
                        let original = unsafe { ptr::read(root) };
                        unsafe { ptr::write(source, None) };
                        drop(original);
                        part
                    }
                    Occupied::Multi(index) => {
                        let row = unsafe { &mut *input.rows.value_ptr(index) };
                        let head = row.links.head_raw();
                        let next = unsafe { input.nodes.next(head) };
                        let part = unsafe { input.nodes.take::<_, true>(head) };
                        if row.totals.nodes.get() == 2 {
                            drop(unsafe { linked::raw::Live::detached(&input.rows, index) });
                            *key = Key::single(next);
                        } else {
                            row.totals.logical = unsafe {
                                NonZero::new_unchecked(
                                    row.totals.logical.get() - part.count().get(),
                                )
                            };
                            unsafe { row.remove_front(next, part.len().get(), part.resident()) };
                        }
                        part
                    }
                };
                match part {
                    Part::Contiguous(owner) => Part::Contiguous(owner),
                    Part::Ranges(owner, ()) => Part::Ranges(owner, proof),
                }
            }
        };
        Some(part)
    }
}

impl Progress {
    /// # Safety
    /// self is Input or the continuation issued for this same source by this
    /// function. Neither value was changed independently during Copying.
    pub unsafe fn try_step<'d, const RETAIN: bool>(
        &mut self,
        source: &mut Option<Data<'d, (), impl Copy>>,
        budget: NonZero<usize>,
        parts: &Count,
    ) -> Result<ControlFlow<storage::Shared<resident::State<'d>>, ()>, storage::AllocError> {
        loop {
            match &mut *self {
                Progress::Input => {
                    let input = ptr::from_mut(source);
                    let Some(value) = source.as_mut() else {
                        return Ok(ControlFlow::Break(
                            storage::Shared::<resident::State<'_>>::default(),
                        ));
                    };
                    let len = match &mut value.state {
                        State::Contiguous { owner, .. } => {
                            let len = owner.len().get();
                            if RETAIN
                                || *parts == Count::ONE
                                || len == buffer::Residency::resident(owner)
                            {
                                let owner = unsafe { ptr::read(owner) };
                                unsafe { ptr::write(input, None) };
                                return Ok(ControlFlow::Break(owner.into_storage()));
                            }
                            len
                        }
                        State::Ranges { owner, .. } => owner.len.get(),
                        State::Plain { root, key } => match unsafe { key.occupied() } {
                            Occupied::Single(index) => {
                                let owner = unsafe { root.get().nodes.take::<_, true>(index) };
                                let original = unsafe { ptr::read(root) };
                                unsafe { ptr::write(input, None) };
                                drop(original);
                                return Ok(ControlFlow::Break(owner.into_storage()));
                            }
                            Occupied::Multi(index) => {
                                unsafe { root.get().rows.value(index) }.totals.len.get()
                            }
                        },
                        State::Ranged { root, key, .. } => match unsafe { key.occupied() } {
                            Occupied::Single(index) => {
                                let metadata = unsafe { &*ptr::from_ref(root.get()) };
                                match unsafe { &mut *metadata.nodes.value_ptr(index) } {
                                    Part::Contiguous(owner) => {
                                        let owner = unsafe { ptr::read(owner) };
                                        let original = unsafe { ptr::read(root) };
                                        unsafe {
                                            ptr::write(input, None);
                                            metadata.nodes.set_next(index, index);
                                        }
                                        drop(unsafe {
                                            linked::raw::Vacant::detached(&metadata.nodes, index)
                                        });
                                        drop(original);
                                        return Ok(ControlFlow::Break(owner.into_storage()));
                                    }
                                    Part::Ranges(owner, _) => owner.len.get(),
                                }
                            }
                            Occupied::Multi(index) => {
                                unsafe { root.get().rows.value(index) }.totals.len.get()
                            }
                        },
                    };
                    let output = storage::Owned::try_with(len)?;
                    *self = Progress::Copying { offset: 0, output };
                }
                Progress::Copying { offset, output } => {
                    let mut left = budget.get();
                    while let Some(value) = source.as_ref() {
                        let bytes = value.front();
                        let len = bytes.len().get();
                        let rest = len - *offset;
                        let amount = left.min(rest);
                        let (written, spare) = buffer::raw::Exclusive::spare_parts(output);
                        let complete = amount == spare.len();
                        unsafe {
                            ptr::copy_nonoverlapping(
                                bytes.as_ref().as_ptr().add(*offset),
                                spare.as_mut_ptr().cast::<u8>(),
                                amount,
                            );
                        }
                        *written += amount as u32;
                        if complete {
                            break;
                        }
                        if amount < rest {
                            *offset += amount;
                            return Ok(ControlFlow::Continue(()));
                        }
                        unsafe { Data::pop_front::<0>(source, len, []) };
                        *offset = 0;
                        left -= amount;
                        if left == 0 {
                            return Ok(ControlFlow::Continue(()));
                        }
                    }
                    let output = unsafe { ptr::read(output) };
                    unsafe { ptr::write(self, Progress::Input) };
                    let output = output.freeze();
                    drop(source.take());
                    return Ok(ControlFlow::Break(output.into()));
                }
            }
        }
    }
}
