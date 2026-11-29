use std::{mem, num::NonZero, ptr};

use crate::buffer::raw::Retain as _;

use super::{Data, Part, State, hold, pool::Header, ranges};
use crate::{
    buffer::{
        self,
        hold::Charge,
        resident,
        segments::{
            self, assembly,
            assembly::total,
            key::{Key, Occupied},
        },
        storage,
    },
    depot::{
        arena::linked::{self, fifo::ends, slots},
        capacity,
    },
    mem::{Rejected, raw},
};

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(super) struct Totals<L = ()> {
    pub(super) nodes: NonZero<u32>,
    pub(super) logical: L,
    pub(super) len: NonZero<usize>,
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
        self.totals.len = unsafe { NonZero::new_unchecked(self.totals.len.get() - len) };
        self.totals.resident -= resident;
        self.links = unsafe { ends::Exclusive::from_ends(next, self.links.tail_raw()) };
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

unsafe fn publish_key<T, L>(
    root: &Header<T, L>,
    links: ends::Exclusive<slots::Index>,
    totals: Totals<L>,
    descriptor: Option<slots::Index>,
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

struct Selection<'d> {
    first: slots::Index,
    last: slots::Index,
    next: slots::Index,
    full_nodes: u32,
    prefix: Totals,
    remaining: NonZero<u32>,
    frontier_resident: usize,
    boundary: Option<ContiguousBoundary<'d>>,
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

pub struct Cut<'a, 'd, const N: usize> {
    source: &'a mut Data<'d, (), std::convert::Infallible>,
    charge: [Charge; N],
    detail: Detail<'d>,
}

// The original Data tag selects this endpoint under the same exclusive loan.
union Detail<'d> {
    contiguous: NonZero<usize>,
    plain: mem::ManuallyDrop<Selection<'d>>,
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

impl<'d> Header<storage::NonEmpty<resident::Shared<'d>>> {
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
            Occupied::Multi(index) => unsafe { self.descriptors.value(index) }.totals,
        }
    }
}

impl Header<Part<'_>, NonZero<u32>> {
    unsafe fn totals(&self, key: &Occupied) -> Totals<NonZero<u32>> {
        match *key {
            Occupied::Single(index) => Totals::part(unsafe { self.nodes.value(index) }),
            Occupied::Multi(index) => unsafe { self.descriptors.value(index) }.totals,
        }
    }
}

fn admit<T, L, const N: usize>(
    root: &Header<T, L>,
    nodes: [capacity::Count; N],
    descriptor: Option<slots::Index>,
    total_nodes: NonZero<u32>,
) -> Result<(), Space> {
    if const { N != 0 } {
        root.nodes.check(nodes[0]).map_err(Space::Nodes)?;
    }
    if total_nodes.get() > 1 && descriptor.is_none() {
        root.descriptors
            .check(capacity::Count::new(1))
            .map_err(Space::Descriptors)?;
    }
    Ok(())
}

// N=0 is the same typed root; N=1 is a distinct root with admitted destination nodes.
// The original key is sole, and descriptor is only a same-root nominated donor.
unsafe fn transfer<S, T: From<S>, L, K, const N: usize>(
    output: &Header<T, K>,
    input: &Header<S, L>,
    original: &Occupied,
    count: [capacity::Count; N],
    descriptor: Option<slots::Index>,
) -> ends::Exclusive<slots::Index> {
    let (links, old_descriptor) = match original {
        Occupied::Single(index) => (unsafe { ends::Exclusive::from_ends(*index, *index) }, None),
        Occupied::Multi(index) => (
            unsafe { ptr::read(&input.descriptors.value(*index).links) },
            Some(*index),
        ),
    };
    let links = if const { N == 0 } {
        links
    } else {
        unsafe { slots::Reserve::new(&output.nodes, count[0]).move_from(&input.nodes, links) }
    };
    if let Some(index) = old_descriptor
        && (N != 0 || descriptor != Some(index))
    {
        drop(unsafe { input.descriptors.detached(index) });
    }
    links
}

unsafe fn append_links<T, L, const FRONT: bool>(
    root: &Header<T, L>,
    target: &mut Key,
    old: Option<&Occupied>,
    incoming: ends::Exclusive<slots::Index>,
    total: Totals<L>,
    descriptor: Option<slots::Index>,
) {
    let links = match old {
        None => incoming,
        Some(old) => {
            let prior = match old {
                Occupied::Single(index) => unsafe { ends::Exclusive::from_ends(*index, *index) },
                Occupied::Multi(index) => unsafe {
                    ptr::read(&root.descriptors.value(*index).links)
                },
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
    *target = unsafe { publish_key(root, links, total, descriptor) };
}

/// # Safety
/// N is zero for an already shared root, or one for a distinct input and node count.
/// EDGE is zero when the final target retains its root, or one for its empty root field.
/// The keys are sole and disjoint; left/right are their unchanged decoded values.
unsafe fn append<T, L: Copy, const N: usize, const EDGE: usize>(
    output: &Header<T, L>,
    target: &mut Key,
    left: Option<Occupied>,
    right: Occupied,
    origin: [(&Header<T, L>, capacity::Count); N],
    root_slot: [&mut mem::MaybeUninit<raw::Owner<Header<T, L>>>; EDGE],
    total: Totals<L>,
) -> Result<(), segments::Error> {
    let descriptor = match &left {
        Some(Occupied::Multi(index)) => Some(*index),
        _ => match &right {
            Occupied::Multi(index) if N == 0 => Some(*index),
            _ => None,
        },
    };
    if const { N == 0 } {
        admit::<_, _, 0>(output, [], descriptor, total.nodes)?;
    } else {
        admit::<_, _, 1>(output, [origin[0].1], descriptor, total.nodes)?;
    }
    if const { EDGE != 0 } {
        root_slot[0].write(output.try_hold().map_err(segments::Error::Retain)?);
    }
    let incoming = if const { N == 0 } {
        unsafe { transfer::<_, _, _, _, 0>(output, output, &right, [], descriptor) }
    } else {
        unsafe { transfer::<_, _, _, _, 1>(output, origin[0].0, &right, [origin[0].1], descriptor) }
    };
    unsafe {
        append_links::<_, _, false>(output, target, left.as_ref(), incoming, total, descriptor)
    };
    Ok(())
}

// Only concrete identity/Part conversions reach this private operation.
// On success origin's edge was consumed; the owning caller suppresses its consumed value's Drop.
unsafe fn try_existing<S, T: From<S>, L, K, const N: usize, const FRONT: bool>(
    output: &Header<T, K>,
    target: &mut Key,
    origin: &mut raw::Owner<Header<S, L>>,
    left: &Occupied,
    right: &Occupied,
    nodes: [capacity::Count; N],
    total: Totals<K>,
) -> Result<(), Space> {
    let descriptor = match left {
        Occupied::Multi(index) => Some(*index),
        _ => match right {
            Occupied::Multi(index) if N == 0 => Some(*index),
            _ => None,
        },
    };
    admit(output, nodes, descriptor, total.nodes)?;
    let incoming =
        unsafe { transfer::<_, _, _, _, N>(output, origin.get(), right, nodes, descriptor) };
    drop(unsafe { ptr::read(origin) });
    unsafe { append_links::<_, _, FRONT>(output, target, Some(left), incoming, total, descriptor) };
    Ok(())
}

// Both original root fields and sole keys stay unchanged on Err.
// On Ok the final target field owns the new root; origin's field was consumed.
unsafe fn grow_fresh<S, T: From<S>, L, K, const FRONT: bool>(
    target_root: &mut raw::Owner<Header<T, K>>,
    target: &mut Key,
    origin: &mut raw::Owner<Header<S, L>>,
    left: &Occupied,
    right: &Occupied,
    counts: (NonZero<u32>, NonZero<u32>),
    total: Totals<K>,
    rejected: Space,
) -> Result<(), assembly::Error> {
    let current = if FRONT { counts.1 } else { counts.0 };
    let fresh = match Header::<T, K>::try_reserve(current.get(), total.nodes) {
        Ok(fresh) => fresh,
        Err(allocation) => {
            return Err(match rejected {
                Space::Nodes(shortage) => assembly::Error::Nodes {
                    shortage,
                    allocation,
                },
                Space::Descriptors(shortage) => assembly::Error::Descriptors {
                    shortage,
                    allocation,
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
                target_root.get(),
                left,
                [capacity::Count::new(counts.0.get())],
                None,
            )
        };
        drop(unsafe { ptr::read(target_root) });
        (first, last)
    } else {
        let first = unsafe {
            transfer::<T, T, K, K, 1>(
                output,
                target_root.get(),
                left,
                [capacity::Count::new(counts.0.get())],
                None,
            )
        };
        drop(unsafe { ptr::read(target_root) });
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
    unsafe { ptr::write(target_root, fresh) };
    Ok(())
}

unsafe fn grow_pair<T, L: Copy>(
    left_root: &mut raw::Owner<Header<T, L>>,
    left_key: &mut Key,
    right_root: &mut raw::Owner<Header<T, L>>,
    right_key: &mut Key,
    left: Occupied,
    right: Occupied,
    counts: (NonZero<u32>, NonZero<u32>),
    total: Totals<L>,
) -> Result<(), assembly::Error> {
    let left_pointer = ptr::from_ref(left_root.get());
    let right_pointer = ptr::from_ref(right_root.get());
    let rejected;
    if ptr::eq(left_pointer, right_pointer) {
        match unsafe {
            try_existing::<_, _, _, _, 0, false>(
                &*left_pointer,
                left_key,
                right_root,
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
                &*right_pointer,
                right_key,
                left_root,
                &right,
                &left,
                [capacity::Count::new(counts.0.get())],
                total,
            )
        } {
            Ok(()) => {
                unsafe { ptr::write(left_root, ptr::read(right_root)) };
                *left_key = unsafe { ptr::read(right_key) };
                return Ok(());
            }
            Err(_) => {}
        }
        match unsafe {
            try_existing::<_, _, _, _, 1, false>(
                &*left_pointer,
                left_key,
                right_root,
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
                &*left_pointer,
                left_key,
                right_root,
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
                &*right_pointer,
                right_key,
                left_root,
                &right,
                &left,
                [capacity::Count::new(counts.0.get())],
                total,
            )
        } {
            Ok(()) => {
                unsafe { ptr::write(left_root, ptr::read(right_root)) };
                *left_key = unsafe { ptr::read(right_key) };
                return Ok(());
            }
            Err(error) => rejected = error,
        }
    }
    unsafe {
        grow_fresh::<_, _, _, _, false>(
            left_root, left_key, right_root, &left, &right, counts, total, rejected,
        )
    }
}

// The final ranged node type can receive a plain node; a plain root cannot hold ranges.
unsafe fn grow_converted<'d, const FRONT: bool>(
    target_root: &mut raw::Owner<Header<Part<'d>, NonZero<u32>>>,
    target: &mut Key,
    origin: &mut raw::Owner<Header<storage::NonEmpty<resident::Shared<'d>>>>,
    left: Occupied,
    right: Occupied,
    counts: (NonZero<u32>, NonZero<u32>),
    total: Totals<NonZero<u32>>,
) -> Result<(), assembly::Error> {
    let output = unsafe { &*ptr::from_ref(target_root.get()) };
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
            target_root,
            target,
            origin,
            &left,
            &right,
            counts,
            total,
            rejected,
        )
    }
}

// value is an initialized field of the same owning caller and is consumed only on Ok.
unsafe fn grow_inline<S, T: From<S>, L: Copy, const FRONT: bool>(
    root: &mut raw::Owner<Header<T, L>>,
    key: &mut Key,
    value: *mut S,
    old: Occupied,
    prior_nodes: NonZero<u32>,
    total: Totals<L>,
) -> Result<(), assembly::Error> {
    let input = unsafe { &*ptr::from_ref(root.get()) };
    let descriptor = match &old {
        Occupied::Multi(index) => Some(*index),
        _ => None,
    };
    let rejected = match admit::<_, _, 1>(input, [capacity::Count::new(1)], descriptor, total.nodes)
    {
        Ok(()) => {
            let index = unsafe {
                slots::Vacant::insert_one(&input.nodes, T::from(ptr::read(value))).into_index()
            };
            let added = unsafe { ends::Exclusive::from_ends(index, index) };
            unsafe {
                append_links::<_, _, FRONT>(input, key, Some(&old), added, total, descriptor)
            };
            return Ok(());
        }
        Err(error) => error,
    };
    let current = if FRONT { 1 } else { prior_nodes.get() };
    let fresh = match Header::<T, L>::try_reserve(current, total.nodes) {
        Ok(fresh) => fresh,
        Err(allocation) => {
            return Err(match rejected {
                Space::Nodes(shortage) => assembly::Error::Nodes {
                    shortage,
                    allocation,
                },
                Space::Descriptors(shortage) => assembly::Error::Descriptors {
                    shortage,
                    allocation,
                },
            });
        }
    };
    let output = unsafe { &*ptr::from_ref(fresh.get()) };
    let (mut first, last) = if FRONT {
        let index = unsafe {
            slots::Vacant::insert_one(&output.nodes, T::from(ptr::read(value))).into_index()
        };
        let first = unsafe { ends::Exclusive::from_ends(index, index) };
        let last = unsafe {
            transfer::<T, T, L, L, 1>(
                output,
                input,
                &old,
                [capacity::Count::new(prior_nodes.get())],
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
                [capacity::Count::new(prior_nodes.get())],
                None,
            )
        };
        drop(unsafe { ptr::read(root) });
        let index = unsafe {
            slots::Vacant::insert_one(&output.nodes, T::from(ptr::read(value))).into_index()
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
    let first =
        unsafe { slots::Vacant::insert_one(&root.nodes, T::from(ptr::read(left))).into_index() };
    let last =
        unsafe { slots::Vacant::insert_one(&root.nodes, T::from(ptr::read(right))).into_index() };
    unsafe { root.nodes.set_next(first, last) };
    let links = unsafe { ends::Exclusive::from_ends(first, last) };
    unsafe { publish_key(root, links, total, None) }
}

// The new ranged root has admitted the original plain nodes and this one range owner.
unsafe fn promote_inline<'d, const FRONT: bool>(
    output: &Header<Part<'d>, NonZero<u32>>,
    origin: &mut raw::Owner<Header<storage::NonEmpty<resident::Shared<'d>>>>,
    old: Occupied,
    count: NonZero<u32>,
    value: *mut ranges::Owned<'d>,
    total: Totals<NonZero<u32>>,
) -> Key {
    let (mut first, last) = if FRONT {
        let index = unsafe {
            slots::Vacant::insert_one(&output.nodes, Part::Ranges(ptr::read(value), ()))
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
            slots::Vacant::insert_one(&output.nodes, Part::Ranges(ptr::read(value), ()))
                .into_index()
        };
        (first, unsafe { ends::Exclusive::from_ends(index, index) })
    };
    unsafe { first.append_chain(&output.nodes, last) };
    unsafe { publish_key(output, first, total, None) }
}

impl Totals<()> {
    fn inline(owner: &storage::NonEmpty<resident::Shared<'_>>) -> Self {
        Self {
            nodes: NonZero::<u32>::MIN,
            logical: (),
            len: owner.len(),
            resident: buffer::Residency::resident(owner),
        }
    }
}

impl Totals<NonZero<u32>> {
    fn ranges(owner: &ranges::Owned<'_>) -> Self {
        Self {
            nodes: NonZero::<u32>::MIN,
            logical: owner.count(),
            len: owner.len,
            resident: owner.resident(),
        }
    }
}

impl<'d> From<ranges::Owned<'d>> for Part<'d> {
    fn from(owner: ranges::Owned<'d>) -> Self {
        Self::Ranges(owner, ())
    }
}

impl<'d, R: Copy> Data<'d, (), R> {
    pub fn try_extend(
        target: &mut Option<Self>,
        source: Self,
    ) -> Result<(), Rejected<Self, assembly::Error>> {
        match target {
            Some(target) => target.try_append(source),
            None => {
                *target = Some(source);
                Ok(())
            }
        }
    }

    pub fn try_append(&mut self, source: Self) -> Result<(), Rejected<Self, assembly::Error>> {
        let mut source = mem::ManuallyDrop::new(source);
        match self.append_from(&mut source) {
            Ok(()) => Ok(()),
            Err(error) => Err(Rejected::new(mem::ManuallyDrop::into_inner(source), error)),
        }
    }

    fn append_from(&mut self, source: &mut Self) -> Result<(), assembly::Error> {
        let output = ptr::addr_of_mut!(self.state);
        match (&mut self.state, &mut source.state) {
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
                    Header::<storage::NonEmpty<resident::Shared<'d>>>::try_reserve(1, total.nodes)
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
                unsafe {
                    grow_inline::<_, _, _, false>(root, key, value, old, prior.nodes, total)
                }?;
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
                unsafe {
                    grow_inline::<_, _, _, false>(root, key, value, old, prior.nodes, total)
                }?;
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
                unsafe {
                    grow_inline::<_, _, _, false>(root, key, value, old, prior.nodes, total)
                }?;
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
                    root: left_root,
                    key: left_key,
                },
                State::Plain {
                    root: right_root,
                    key: right_key,
                },
            ) => {
                let left = unsafe { left_key.occupied() };
                let right = unsafe { right_key.occupied() };
                let prior = unsafe { left_root.get().totals(&left) };
                let added = unsafe { right_root.get().totals(&right) };
                let total = prior.try_join(added).map_err(assembly::Error::Total)?;
                unsafe {
                    grow_pair(
                        left_root,
                        left_key,
                        right_root,
                        right_key,
                        left,
                        right,
                        (prior.nodes, added.nodes),
                        total,
                    )
                }?;
            }
            (
                State::Ranged {
                    root: left_root,
                    key: left_key,
                    ranges: _,
                },
                State::Ranged {
                    root: right_root,
                    key: right_key,
                    ranges: _,
                },
            ) => {
                let left = unsafe { left_key.occupied() };
                let right = unsafe { right_key.occupied() };
                let prior = unsafe { left_root.get().totals(&left) };
                let added = unsafe { right_root.get().totals(&right) };
                let total = prior.try_join(added).map_err(assembly::Error::Total)?;
                unsafe {
                    grow_pair(
                        left_root,
                        left_key,
                        right_root,
                        right_key,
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
                    key: source_key,
                },
            ) => {
                let left = unsafe { key.occupied() };
                let right = unsafe { source_key.occupied() };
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
                    key: source_key,
                },
                State::Ranged { root, key, ranges },
            ) => {
                let left = unsafe { key.occupied() };
                let right = unsafe { source_key.occupied() };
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
}

impl<'d> Header<storage::NonEmpty<resident::Shared<'d>>> {
    /// # Safety
    /// Both keys exclusively own disjoint partitions in this root; no node loans remain.
    pub unsafe fn try_join(
        &self,
        target: &mut Key,
        source: &mut Key,
    ) -> Result<(), segments::Error> {
        let Some(right) = source.state() else {
            return Ok(());
        };
        let Some(left) = target.state() else {
            mem::swap(target, source);
            return Ok(());
        };
        let total = unsafe { self.totals(&left) }.try_join(unsafe { self.totals(&right) })?;
        unsafe { append::<_, _, 0, 0>(self, target, Some(left), right, [], [], total) }?;
        *source = Key::EMPTY;
        Ok(())
    }
}

impl<'d> Header<storage::NonEmpty<resident::Shared<'d>>> {
    /// # Safety
    /// target is sole in this live root and no node loans remain.
    /// N is zero for source's same native root, or one for a distinct source root.
    /// Any pooled source key is sole and disjoint from target.
    pub unsafe fn try_append<const N: usize, I: Copy>(
        &self,
        target: &mut Key,
        source: Data<'d, I, std::convert::Infallible>,
    ) -> Result<(), Rejected<Data<'d, I, std::convert::Infallible>, segments::Error>> {
        let mut source = mem::ManuallyDrop::new(source);
        match unsafe { self.append_from::<N, I>(target, &mut source) } {
            Ok(()) => Ok(()),
            Err(error) => Err(Rejected::new(mem::ManuallyDrop::into_inner(source), error)),
        }
    }

    unsafe fn append_from<const N: usize, I: Copy>(
        &self,
        target: &mut Key,
        source: &mut Data<'d, I, std::convert::Infallible>,
    ) -> Result<(), segments::Error> {
        match &mut source.state {
            State::Contiguous { owner, .. } => unsafe { self.insert(target, owner) }?,
            State::Plain { root, key } => {
                let right = unsafe { key.occupied() };
                match target.state() {
                    None if N == 0 => *target = unsafe { ptr::read(key) },
                    left => {
                        let input = if const { N == 0 } { self } else { root.get() };
                        let added = unsafe { input.totals(&right) };
                        let total = match &left {
                            None => added,
                            Some(left) => unsafe { self.totals(left) }.try_join(added)?,
                        };
                        if const { N == 0 } {
                            unsafe {
                                append::<_, _, 0, 0>(self, target, left, right, [], [], total)?;
                            }
                        } else {
                            unsafe {
                                append::<_, _, 1, 0>(
                                    self,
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
}

impl<'d, I: Copy> Data<'d, I, std::convert::Infallible> {
    /// # Safety
    /// Both values were issued from this native root. Every pooled key is sole,
    /// disjoint, and belongs to root; no node or byte loans remain.
    pub unsafe fn try_join<J: Copy + buffer::raw::Convert<I>>(
        target: &mut Option<Self>,
        source: Data<'d, J, std::convert::Infallible>,
        root: &Header<storage::NonEmpty<resident::Shared<'d>>>,
    ) -> Result<(), Rejected<Data<'d, J, std::convert::Infallible>, segments::Error>> {
        let Some(target) = target else {
            let source = mem::ManuallyDrop::new(source);
            let state = match unsafe { ptr::read(&source.state) } {
                State::Contiguous { owner, inline } => State::Contiguous {
                    owner,
                    inline: buffer::raw::Convert::into(inline),
                },
                State::Plain { root, key } => State::Plain { root, key },
                State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match ranges {},
            };
            *target = Some(Self { state });
            return Ok(());
        };
        let mut source = mem::ManuallyDrop::new(source);
        match unsafe { target.join_from(&mut source, root) } {
            Ok(()) => Ok(()),
            Err(error) => Err(Rejected::new(mem::ManuallyDrop::into_inner(source), error)),
        }
    }

    unsafe fn join_from<J: Copy>(
        &mut self,
        source: &mut Data<'d, J, std::convert::Infallible>,
        root: &Header<storage::NonEmpty<resident::Shared<'d>>>,
    ) -> Result<(), segments::Error> {
        let target_slot = ptr::addr_of_mut!(self.state);
        match &mut self.state {
            State::Plain { key, .. } => return unsafe { root.append_from::<0, J>(key, source) },
            State::Contiguous { owner: left, .. } => match &mut source.state {
                State::Plain {
                    root: input,
                    key: incoming,
                } => {
                    let right = unsafe { incoming.occupied() };
                    let total =
                        Totals::<()>::inline(left).try_join(unsafe { root.totals(&right) })?;
                    let descriptor = match &right {
                        Occupied::Multi(index) => Some(*index),
                        Occupied::Single(_) => None,
                    };
                    admit::<_, _, 1>(root, [capacity::Count::new(1)], descriptor, total.nodes)?;
                    let index = unsafe {
                        slots::Vacant::insert_one(&root.nodes, ptr::read(left)).into_index()
                    };
                    let links = unsafe { ends::Exclusive::from_ends(index, index) };
                    unsafe {
                        append_links::<_, _, true>(
                            root,
                            incoming,
                            Some(&right),
                            links,
                            total,
                            descriptor,
                        );
                    }
                    let output = State::Plain {
                        root: unsafe { ptr::read(input) },
                        key: unsafe { ptr::read(incoming) },
                    };
                    unsafe { ptr::write(target_slot, output) };
                }
                State::Contiguous { owner: right, .. } => {
                    let total = Totals::<()>::inline(left).try_join(Totals::<()>::inline(right))?;
                    admit::<_, _, 1>(root, [capacity::Count::new(2)], None, total.nodes)?;
                    let edge = root.try_hold().map_err(segments::Error::Retain)?;
                    let key = unsafe { initial_pair(root, left, right, total) };
                    unsafe { ptr::write(target_slot, State::Plain { root: edge, key }) };
                }
                State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match *ranges {},
            },
            State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match *ranges {},
        }
        Ok(())
    }
}

impl<'d> Header<storage::NonEmpty<resident::Shared<'d>>> {
    /// # Safety
    /// key exclusively owns its live partition in this root; no node loans remain.
    pub unsafe fn try_insert(
        &self,
        key: &mut Key,
        owner: storage::NonEmpty<resident::Shared<'d>>,
    ) -> Result<(), Rejected<storage::NonEmpty<resident::Shared<'d>>, segments::Error>> {
        let mut owner = mem::ManuallyDrop::new(owner);
        match unsafe { self.insert(key, &mut owner) } {
            Ok(()) => Ok(()),
            Err(error) => Err(Rejected::new(mem::ManuallyDrop::into_inner(owner), error)),
        }
    }

    // owner is the original exclusive field; Err leaves it unchanged, Ok consumes it.
    #[inline(always)]
    unsafe fn insert(
        &self,
        key: &mut Key,
        owner: &mut storage::NonEmpty<resident::Shared<'d>>,
    ) -> Result<(), segments::Error> {
        let Some(state) = key.state() else {
            let Some(node) = self.nodes.vacant() else {
                return Err(segments::Error::SegmentCapacity(capacity::Shortage::ONE));
            };
            *key = Key::single(unsafe { node.insert(ptr::read(owner)).into_index() });
            return Ok(());
        };
        let prior = unsafe { self.totals(&state) };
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
        if let Err(error) = self.nodes.check(capacity::Count::new(1)) {
            return Err(segments::Error::SegmentCapacity(error));
        }
        match state {
            Occupied::Single(first) => {
                let Some(descriptor) = self.descriptors.vacant() else {
                    return Err(segments::Error::ChainCapacity(capacity::Shortage::ONE));
                };
                let index = unsafe {
                    slots::Vacant::insert_one(&self.nodes, ptr::read(owner)).into_index()
                };
                unsafe { self.nodes.set_next(first, index) };
                let links = unsafe { ends::Exclusive::from_ends(first, index) };
                *key = Key::multi(unsafe {
                    descriptor.insert(Descriptor { links, totals }).into_index()
                });
            }
            Occupied::Multi(descriptor_index) => {
                let index = unsafe {
                    slots::Vacant::insert_one(&self.nodes, ptr::read(owner)).into_index()
                };
                let descriptor = unsafe { &mut *self.descriptors.value_ptr(descriptor_index) };
                unsafe { descriptor.links.append_end(&self.nodes, index) };
                descriptor.totals = totals;
            }
        }
        Ok(())
    }
}

pub(super) unsafe fn head<T, L>(root: &Header<T, L>, key: &Occupied) -> slots::Index {
    match *key {
        Occupied::Single(index) => index,
        Occupied::Multi(index) => unsafe { root.descriptors.value(index) }.links.head_raw(),
    }
}

pub unsafe fn front<'a, T, L>(root: &'a Header<T, L>, key: &'a Key) -> Option<&'a T> {
    let key = key.state()?;
    let index = unsafe { head(root, &key) };
    Some(unsafe { root.nodes.value(index) })
}

impl<I: Copy, R: Copy> Data<'_, I, R> {
    pub fn len(&self) -> NonZero<usize> {
        match &self.state {
            State::Contiguous { owner, .. } => owner.len(),
            State::Ranges { owner, .. } => owner.len,
            State::Plain { root, key } => match unsafe { key.occupied() } {
                Occupied::Single(index) => unsafe { root.get().nodes.value(index) }.len(),
                Occupied::Multi(index) => unsafe { root.get().descriptors.value(index) }.totals.len,
            },
            State::Ranged { root, key, .. } => match unsafe { key.occupied() } {
                Occupied::Single(index) => unsafe { root.get().nodes.value(index) }.len(),
                Occupied::Multi(index) => unsafe { root.get().descriptors.value(index) }.totals.len,
            },
        }
    }

    pub fn count(&self) -> NonZero<u32> {
        let count = match &self.state {
            State::Contiguous { .. } => return NonZero::<u32>::MIN,
            State::Ranges { owner, .. } => owner.count(),
            State::Plain { root, key } => match unsafe { key.occupied() } {
                Occupied::Single(_) => return NonZero::<u32>::MIN,
                Occupied::Multi(index) => {
                    unsafe { root.get().descriptors.value(index) }.totals.nodes
                }
            },
            State::Ranged { root, key, .. } => match unsafe { key.occupied() } {
                Occupied::Single(index) => unsafe { root.get().nodes.value(index) }.count(),
                Occupied::Multi(index) => {
                    unsafe { root.get().descriptors.value(index) }
                        .totals
                        .logical
                }
            },
        };
        count
    }

    pub fn part_count(&self) -> NonZero<u32> {
        let count = match &self.state {
            State::Contiguous { .. } | State::Ranges { .. } => return NonZero::<u32>::MIN,
            State::Plain { root, key } => match unsafe { key.occupied() } {
                Occupied::Single(_) => return NonZero::<u32>::MIN,
                Occupied::Multi(index) => {
                    unsafe { root.get().descriptors.value(index) }.totals.nodes
                }
            },
            State::Ranged { root, key, .. } => match unsafe { key.occupied() } {
                Occupied::Single(_) => return NonZero::<u32>::MIN,
                Occupied::Multi(index) => {
                    unsafe { root.get().descriptors.value(index) }.totals.nodes
                }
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
                    Occupied::Multi(index) => unsafe { root.get().descriptors.value(index) }
                        .links
                        .head_raw(),
                };
                unsafe { root.get().nodes.value(index) }.as_ref()
            }
            State::Ranged { root, key, .. } => {
                let index = match unsafe { key.occupied() } {
                    Occupied::Single(index) => index,
                    Occupied::Multi(index) => unsafe { root.get().descriptors.value(index) }
                        .links
                        .head_raw(),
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
                Occupied::Multi(index) => {
                    unsafe { root.get().descriptors.value(index) }
                        .totals
                        .resident
                }
            },
            State::Ranged { root, key, .. } => match unsafe { key.occupied() } {
                Occupied::Single(index) => unsafe { root.get().nodes.value(index) }.resident(),
                Occupied::Multi(index) => {
                    unsafe { root.get().descriptors.value(index) }
                        .totals
                        .resident
                }
            },
        }
    }
}

impl<'d> Header<storage::NonEmpty<resident::Shared<'d>>> {
    /// # Safety
    /// key is an unchanged live partition in this root.
    pub unsafe fn len(&self, key: &Key) -> usize {
        match key.state() {
            None => 0,
            Some(Occupied::Single(index)) => unsafe { self.nodes.value(index) }.len().get(),
            Some(Occupied::Multi(index)) => {
                unsafe { self.descriptors.value(index) }.totals.len.get()
            }
        }
    }

    /// # Safety
    /// key is an unchanged live partition in this root.
    pub unsafe fn count(&self, key: &Key) -> segments::Count {
        match key.state() {
            None => segments::Count::EMPTY,
            Some(Occupied::Single(_)) => segments::Count::ONE,
            Some(Occupied::Multi(index)) => {
                segments::Count::new(unsafe { self.descriptors.value(index) }.totals.nodes.get())
            }
        }
    }

    /// # Safety
    /// key is an unchanged live partition in this root.
    pub unsafe fn resident(&self, key: &Key) -> usize {
        match key.state() {
            None => 0,
            Some(Occupied::Single(index)) => {
                buffer::Residency::resident(unsafe { self.nodes.value(index) })
            }
            Some(Occupied::Multi(index)) => {
                unsafe { self.descriptors.value(index) }.totals.resident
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
                segments: unsafe { self.descriptors.value(index) }.totals.nodes.get() as usize,
                chains: 1,
            },
        }
    }
}

impl<'d> Header<storage::NonEmpty<resident::Shared<'d>>> {
    /// # Safety
    /// key owns an unchanged live partition in self for the returned borrow.
    pub unsafe fn runs<'a>(
        &'a self,
        key: &'a Key,
    ) -> (
        usize,
        linked::Iter<'a, storage::NonEmpty<resident::Shared<'d>>>,
    ) {
        let (len, first) = match key.state() {
            None => (0, slots::Index::NONE),
            Some(Occupied::Single(index)) => {
                (unsafe { self.nodes.value(index) }.len().get(), index)
            }
            Some(Occupied::Multi(index)) => {
                let descriptor = unsafe { self.descriptors.value(index) };
                (descriptor.totals.len.get(), descriptor.links.head_raw())
            }
        };
        (len, unsafe { linked::Iter::new(&self.nodes, first) })
    }
}

/// # Safety
/// key is the sole live partition in root, with no outstanding node or descriptor
/// loans. root remains live through the complete return of that partition.
/// The consumed key may only be overwritten or dropped after this call.
pub unsafe fn clear_key<T, L>(root: &Header<T, L>, key: &Key) {
    match key.state() {
        None => {}
        Some(Occupied::Single(index)) => unsafe { clear::<false, _, _>(root, index) },
        Some(Occupied::Multi(index)) => unsafe { clear::<true, _, _>(root, index) },
    }
}

/// # Safety
/// This static phase owns the initialized single node or complete descriptor
/// partition at index in this retained root.
unsafe fn clear<const MANY: bool, T, L>(root: &Header<T, L>, index: slots::Index) {
    if MANY {
        let descriptor = unsafe { root.descriptors.detached(index) };
        drop(unsafe { slots::Drain::new(&root.nodes, descriptor.get().links.head_raw()) });
        drop(descriptor);
    } else {
        drop(unsafe { root.nodes.detached(index) });
    }
}

unsafe fn suffix<'d>(
    root: &Header<storage::NonEmpty<resident::Shared<'d>>>,
    key: &mut Key,
    head: slots::Index,
    remaining: NonZero<u32>,
    removed_len: usize,
    removed_resident: usize,
    donor: Option<slots::Index>,
) {
    if let Occupied::Multi(index) = unsafe { key.occupied() } {
        if remaining.get() > 1 {
            let descriptor = unsafe { &mut *root.descriptors.value_ptr(index) };
            descriptor.links =
                unsafe { ends::Exclusive::from_ends(head, descriptor.links.tail_raw()) };
            descriptor.totals.nodes = remaining;
            descriptor.totals.len =
                unsafe { NonZero::new_unchecked(descriptor.totals.len.get() - removed_len) };
            descriptor.totals.resident -= removed_resident;
            return;
        }
        if donor != Some(index) {
            drop(unsafe { root.descriptors.detached(index) });
        }
    }
    *key = Key::single(head);
}

impl<'d> Data<'d, (), std::convert::Infallible> {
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
                    plain: mem::ManuallyDrop::new(selected),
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

// The original final Data exclusively owns this key and admits a strict prefix.
unsafe fn select_plain<'d, const N: usize>(
    root: &Header<storage::NonEmpty<resident::Shared<'d>>>,
    key: &Key,
    amount: NonZero<usize>,
) -> (Selection<'d>, [Charge; N]) {
    let mut charge = [Charge::default(); N];
    let (before_nodes, first) = match unsafe { key.occupied() } {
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
                    last: slots::Index::NONE,
                    next: index,
                    full_nodes: 0,
                    prefix,
                    remaining: NonZero::<u32>::MIN,
                    frontier_resident: resident,
                    boundary: Some(ContiguousBoundary {
                        source: owner,
                        amount,
                    }),
                },
                charge,
            );
        }
        Occupied::Multi(index) => {
            let descriptor = unsafe { root.descriptors.value(index) };
            (descriptor.totals.nodes, descriptor.links.head_raw())
        }
    };
    let mut next = first;
    let mut last = slots::Index::NONE;
    let mut full_nodes = 0u32;
    let mut full_resident = 0usize;
    let mut left = amount;
    let (boundary, frontier_resident) = loop {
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
                Some(ContiguousBoundary {
                    source: owner,
                    amount: left,
                }),
                resident,
            );
        }
        full_nodes += 1;
        full_resident += resident;
        last = next;
        next = unsafe { root.nodes.next(next) };
        match NonZero::new(left.get() - len) {
            Some(remaining) => left = remaining,
            None => break (None, 0),
        }
    };
    let nodes = unsafe { NonZero::new_unchecked(full_nodes + u32::from(boundary.is_some())) };
    let remaining = unsafe { NonZero::new_unchecked(before_nodes.get() - full_nodes) };
    let prefix = Totals {
        nodes,
        logical: (),
        len: amount,
        resident: full_resident + frontier_resident,
    };
    (
        Selection {
            first,
            last,
            next,
            full_nodes,
            prefix,
            remaining,
            frontier_resident,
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

    pub fn split_charges(&self) -> [Charge; N] {
        let mut output = [Charge::default(); N];
        if N == 1 {
            let resident = match &self.source.state {
                State::Contiguous { .. } => self.charge[0].resident_bytes,
                State::Plain { .. } => unsafe { self.detail.plain.frontier_resident },
                State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match *ranges {},
            };
            for item in &mut output {
                *item = Charge::from_split(resident);
            }
        }
        output
    }

    pub fn released_charges(&self) -> [Charge; N] {
        let mut output = self.charge;
        for (charge, split) in output.iter_mut().zip(self.split_charges()) {
            charge.resident_bytes -= split.resident_bytes;
            charge.owners -= split.owners;
        }
        output
    }
}

impl<'d, const N: usize> AsRef<Data<'d, (), std::convert::Infallible>> for Cut<'_, 'd, N> {
    fn as_ref(&self) -> &Data<'d, (), std::convert::Infallible> {
        self.source
    }
}

impl<'d, const N: usize> Cut<'_, 'd, N> {
    pub fn write(
        self,
        output: &mut mem::MaybeUninit<Data<'d, (), std::convert::Infallible>>,
    ) -> Result<(), segments::Error> {
        let Self {
            source,
            detail,
            charge: _,
        } = self;
        let source_slot = ptr::addr_of_mut!(source.state);
        let destination = unsafe { ptr::addr_of_mut!((*output.as_mut_ptr()).state) };
        match &mut source.state {
            State::Contiguous { owner, .. } => {
                let amount = unsafe { detail.contiguous };
                let edge = owner
                    .get_ref()
                    .owner()
                    .try_retain()
                    .map_err(segments::Error::Retain)?;
                // SAFETY: the original exclusive loan retains this strict prefix.
                let owner = unsafe { owner.split_retained(amount, edge) };
                unsafe { ptr::write(destination, State::Contiguous { owner, inline: () }) };
                Ok(())
            }
            State::Plain { root, key } => {
                let selected = unsafe { mem::ManuallyDrop::into_inner(detail.plain) };

                let pointer = ptr::from_ref(root.get());
                let input = unsafe { &*pointer };
                let cut = match selected.boundary {
                    Some(boundary) => {
                        let owner = unsafe { &mut *boundary.source };
                        let edge = owner
                            .get_ref()
                            .owner()
                            .try_retain()
                            .map_err(segments::Error::Retain)?;
                        Some((owner, edge, boundary.amount))
                    }
                    None => None,
                };
                if selected.prefix.nodes.get() == 1 {
                    let owner = match cut {
                        Some((owner, edge, amount)) => unsafe {
                            owner.split_retained(amount, edge)
                        },
                        None => unsafe { input.nodes.take::<_, true>(selected.first) },
                    };
                    unsafe {
                        suffix(
                            input,
                            key,
                            selected.next,
                            selected.remaining,
                            selected.prefix.len.get(),
                            selected.prefix.resident - selected.frontier_resident,
                            None,
                        )
                    };
                    if selected.remaining.get() == 1 {
                        let remaining = unsafe { input.nodes.take::<_, true>(selected.next) };
                        let original = unsafe { ptr::read(root) };
                        unsafe {
                            ptr::write(
                                source_slot,
                                State::Contiguous {
                                    owner: remaining,
                                    inline: (),
                                },
                            )
                        };
                        drop(original);
                    }
                    unsafe { ptr::write(destination, State::Contiguous { owner, inline: () }) };
                    return Ok(());
                }
                if selected.remaining.get() == 1 {
                    // A multi prefix and a nonempty suffix retain the original descriptor.
                    let descriptor = unsafe { key.multi_index() };
                    let split = match cut {
                        Some((owner, edge, amount)) => {
                            Some(unsafe { owner.split_retained(amount, edge) })
                        }
                        None => None,
                    };
                    let (remaining, vacancy) =
                        unsafe { input.nodes.detached(selected.next) }.take();
                    let original = unsafe { ptr::read(root) };
                    unsafe {
                        ptr::write(
                            source_slot,
                            State::Contiguous {
                                owner: remaining,
                                inline: (),
                            },
                        )
                    };
                    let split = match split {
                        Some(owner) => unsafe { vacancy.insert(owner).into_index() },
                        None => {
                            drop(vacancy);
                            slots::Index::NONE
                        }
                    };
                    unsafe { input.nodes.set_next(selected.last, split) };
                    let tail = if split == slots::Index::NONE {
                        selected.last
                    } else {
                        split
                    };
                    let links = unsafe { ends::Exclusive::from_ends(selected.first, tail) };
                    let key =
                        unsafe { publish_key(input, links, selected.prefix, Some(descriptor)) };
                    unsafe {
                        ptr::write(
                            destination,
                            State::Plain {
                                root: original,
                                key,
                            },
                        )
                    };
                    return Ok(());
                }
                unsafe { raw::Edge::try_retain(input) }.map_err(segments::Error::Retain)?;
                let retained = unsafe { raw::Owner::from_raw(ptr::NonNull::from(input)) };
                input
                    .nodes
                    .check(capacity::Count::new(u32::from(cut.is_some())))
                    .map_err(segments::Error::SegmentCapacity)?;
                input
                    .descriptors
                    .check(capacity::Count::new(1))
                    .map_err(segments::Error::ChainCapacity)?;
                let split = match cut {
                    Some((owner, edge, amount)) => {
                        let owner = unsafe { owner.split_retained(amount, edge) };
                        unsafe { slots::Vacant::insert_one(&input.nodes, owner).into_index() }
                    }
                    None => slots::Index::NONE,
                };
                unsafe {
                    suffix(
                        input,
                        key,
                        selected.next,
                        selected.remaining,
                        selected.prefix.len.get(),
                        selected.prefix.resident - selected.frontier_resident,
                        None,
                    )
                };
                unsafe { input.nodes.set_next(selected.last, split) };
                let tail = if split == slots::Index::NONE {
                    selected.last
                } else {
                    split
                };
                let links = unsafe { ends::Exclusive::from_ends(selected.first, tail) };
                let key = unsafe { publish_key(input, links, selected.prefix, None) };
                unsafe {
                    ptr::write(
                        destination,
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

// This sole node and its unchanged range capability are consumed into the
// disjoint final field. The caller returns its original vacant node afterward.
unsafe fn write_node<'a, 'd, R: Copy>(
    root: &'a Header<Part<'d>, NonZero<u32>>,
    index: slots::Index,
    destination: *mut Option<Data<'d, (), R>>,
    ranges: R,
) -> slots::Vacant<Part<'d>, &'a slots::Store<Part<'d>>> {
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
        ptr::write(destination, Some(Data { state }));
        root.nodes.set_next(index, index);
        slots::Vacant::detached(&root.nodes, index)
    }
}

impl<const N: usize> Cut<'_, '_, N> {
    pub fn discard(self) {
        let Self {
            source,
            detail,
            charge: _,
        } = self;
        let destination = ptr::addr_of_mut!(source.state);
        match &mut source.state {
            State::Contiguous { owner, .. } => unsafe { owner.consume_prefix(detail.contiguous) },
            State::Plain { root, key } => {
                let selected = unsafe { mem::ManuallyDrop::into_inner(detail.plain) };
                if let Some(boundary) = selected.boundary {
                    unsafe { boundary.discard() };
                }
                let input = unsafe { &*ptr::from_ref(root.get()) };
                unsafe {
                    suffix(
                        input,
                        key,
                        selected.next,
                        selected.remaining,
                        selected.prefix.len.get(),
                        selected.prefix.resident - selected.frontier_resident,
                        None,
                    )
                };
                if selected.remaining.get() == 1 {
                    let owner = unsafe { input.nodes.take::<_, true>(selected.next) };
                    let original = unsafe { ptr::read(root) };
                    unsafe { ptr::write(destination, State::Contiguous { owner, inline: () }) };
                    unsafe {
                        retire_prefix(
                            &input.nodes,
                            selected.first,
                            selected.last,
                            selected.full_nodes,
                        )
                    };
                    drop(original);
                } else {
                    unsafe {
                        retire_prefix(
                            &input.nodes,
                            selected.first,
                            selected.last,
                            selected.full_nodes,
                        )
                    };
                }
            }
            State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match *ranges {},
        }
    }
}

// This exact prefix is detached from the still-live original root.
// Drain drops the original values; it does not return T through an intermediate.
unsafe fn retire_prefix<T>(
    nodes: &slots::Store<T>,
    first: slots::Index,
    last: slots::Index,
    count: u32,
) {
    if count != 0 {
        unsafe { nodes.set_next(last, slots::Index::NONE) };
        drop(unsafe { slots::Drain::new(nodes, first) });
    }
}

impl<'d> Header<storage::NonEmpty<resident::Shared<'d>>> {
    /// # Safety
    /// key solely owns this root's partition and no node loans remain.
    pub unsafe fn try_take(
        &self,
        key: &mut Key,
        amount: usize,
    ) -> Result<Option<Data<'d, (), std::convert::Infallible>>, segments::Error> {
        let whole = unsafe { self.len(key) };
        buffer::write::consume::Error::check(amount, whole).map_err(segments::Error::Boundary)?;
        let Some(amount) = NonZero::new(amount) else {
            return Ok(None);
        };
        if amount.get() == whole {
            let state = match unsafe { key.occupied() } {
                Occupied::Single(index) => {
                    let owner = unsafe { self.nodes.take::<_, true>(index) };
                    *key = Key::EMPTY;
                    State::Contiguous { owner, inline: () }
                }
                Occupied::Multi(_) => {
                    let root = self.try_hold().map_err(segments::Error::Retain)?;
                    let key = mem::replace(key, Key::EMPTY);
                    State::Plain { root, key }
                }
            };
            return Ok(Some(Data { state }));
        }
        let (selected, []) = unsafe { select_plain::<0>(self, key, amount) };
        let cut = match &selected.boundary {
            Some(boundary) => {
                let owner = unsafe { &mut *boundary.source };
                let edge = owner
                    .get_ref()
                    .owner()
                    .try_retain()
                    .map_err(segments::Error::Retain)?;
                Some((owner, edge, boundary.amount))
            }
            None => None,
        };
        if selected.prefix.nodes.get() == 1 {
            let owner = match cut {
                Some((owner, edge, amount)) => unsafe { owner.split_retained(amount, edge) },
                None => unsafe { self.nodes.take::<_, true>(selected.first) },
            };
            unsafe {
                suffix(
                    self,
                    key,
                    selected.next,
                    selected.remaining,
                    selected.prefix.len.get(),
                    selected.prefix.resident - selected.frontier_resident,
                    None,
                )
            };
            return Ok(Some(Data {
                state: State::Contiguous { owner, inline: () },
            }));
        }
        let root = self.try_hold().map_err(segments::Error::Retain)?;
        self.nodes
            .check(capacity::Count::new(u32::from(cut.is_some())))
            .map_err(segments::Error::SegmentCapacity)?;
        let donor = if selected.remaining.get() == 1 {
            match unsafe { key.occupied() } {
                Occupied::Multi(index) => Some(index),
                _ => None,
            }
        } else {
            None
        };
        if donor.is_none() {
            self.descriptors
                .check(capacity::Count::new(1))
                .map_err(segments::Error::ChainCapacity)?;
        }
        let split = match cut {
            Some((owner, frontier, amount)) => {
                let owner = unsafe { owner.split_retained(amount, frontier) };
                unsafe { slots::Vacant::insert_one(&self.nodes, owner).into_index() }
            }
            None => slots::Index::NONE,
        };
        unsafe {
            suffix(
                self,
                key,
                selected.next,
                selected.remaining,
                selected.prefix.len.get(),
                selected.prefix.resident - selected.frontier_resident,
                donor,
            );
            self.nodes.set_next(selected.last, split);
        }
        let tail = if split == slots::Index::NONE {
            selected.last
        } else {
            split
        };
        let links = unsafe { ends::Exclusive::from_ends(selected.first, tail) };
        let key = unsafe { publish_key(self, links, selected.prefix, donor) };
        Ok(Some(Data {
            state: State::Plain { root, key },
        }))
    }
}

// This exact plain node transfers its byte owner into the final Data field.

impl<'d> Header<storage::NonEmpty<resident::Shared<'d>>> {
    /// # Safety
    /// key solely owns this root's partition, with no outstanding node loans.
    pub unsafe fn pop(&self, key: &mut Key) -> Option<storage::NonEmpty<resident::Shared<'d>>> {
        let original = key.state()?;
        let head = match original {
            Occupied::Single(index) => {
                *key = Key::EMPTY;
                index
            }
            Occupied::Multi(index) => {
                let descriptor = unsafe { &mut *self.descriptors.value_ptr(index) };
                let head = descriptor.links.head_raw();
                if descriptor.totals.nodes.get() == 2 {
                    *key = Key::single(descriptor.links.tail_raw());
                    drop(unsafe { self.descriptors.detached(index) });
                } else {
                    let owner = unsafe { self.nodes.value(head) };
                    unsafe {
                        descriptor.remove_front(
                            self.nodes.next(head),
                            owner.len().get(),
                            buffer::Residency::resident(owner),
                        )
                    };
                }
                head
            }
        };
        Some(unsafe { self.nodes.take::<_, true>(head) })
    }

    /// # Safety
    /// key is the sole unchanged partition, whole is its exact length, and amount <= whole.
    pub unsafe fn consume(&self, key: &mut Key, amount: NonZero<usize>, whole: usize) {
        match unsafe { key.occupied() } {
            Occupied::Single(index) => {
                if amount.get() == whole {
                    unsafe { clear::<false, _, _>(self, index) };
                    *key = Key::EMPTY;
                } else {
                    unsafe { (&mut *self.nodes.value_ptr(index)).consume_prefix(amount) };
                }
            }
            Occupied::Multi(index) => {
                if amount.get() == whole {
                    unsafe { clear::<true, _, _>(self, index) };
                    *key = Key::EMPTY;
                } else {
                    let (selected, []) = unsafe { select_plain::<0>(self, key, amount) };
                    unsafe { discard_plain(self, key, selected) };
                }
            }
        }
    }

    /// # Safety
    /// key is the sole unchanged partition and whole is its exact length.
    /// output.len() <= whole; output does not overlap the retained source bytes.
    pub unsafe fn copy_prefix(&self, key: &mut Key, output: &mut [u8], whole: usize) {
        let Some(amount) = NonZero::new(output.len()) else {
            return;
        };
        let original = unsafe { key.occupied() };
        if amount.get() == whole {
            unsafe { copy_whole(self, key, original, output.as_mut_ptr()) };
            return;
        }
        match original {
            Occupied::Single(index) => {
                let owner = unsafe { &mut *self.nodes.value_ptr(index) };
                unsafe {
                    ptr::copy_nonoverlapping(
                        owner.as_ref().as_ptr(),
                        output.as_mut_ptr(),
                        amount.get(),
                    );
                }
                unsafe { owner.consume_prefix(amount) };
            }
            Occupied::Multi(index) => {
                let row = unsafe { self.descriptors.value(index) };
                let first = row.links.head_raw();
                let before_nodes = row.totals.nodes;
                let mut next = first;
                let mut last = slots::Index::NONE;
                let mut full_nodes = 0;
                let mut full_resident = 0;
                let mut left = amount;
                let boundary = loop {
                    let owner = unsafe { self.nodes.value(next) };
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
                    full_nodes += 1;
                    full_resident += buffer::Residency::resident(owner);
                    last = next;
                    next = unsafe { self.nodes.next(next) };
                    match NonZero::new(left.get() - len) {
                        Some(remaining) => left = remaining,
                        None => break None,
                    }
                };
                // Every immutable byte loan above ended. Reacquire only the
                // original frontier field after all copies have completed.
                if let Some(boundary) = boundary {
                    unsafe { (&mut *self.nodes.value_ptr(next)).consume_prefix(boundary) };
                }
                let remaining = unsafe { NonZero::new_unchecked(before_nodes.get() - full_nodes) };
                unsafe {
                    suffix(
                        self,
                        key,
                        next,
                        remaining,
                        amount.get(),
                        full_resident,
                        None,
                    )
                };
                unsafe { retire_prefix(&self.nodes, first, last, full_nodes) };
            }
        }
    }
}

unsafe fn discard_plain<'d>(
    root: &Header<storage::NonEmpty<resident::Shared<'d>>>,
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
            selected.remaining,
            selected.prefix.len.get(),
            selected.prefix.resident - selected.frontier_resident,
            None,
        )
    };
    unsafe {
        retire_prefix(
            &root.nodes,
            selected.first,
            selected.last,
            selected.full_nodes,
        )
    };
}

/// # Safety
/// The distinct roots retain this unchanged proper prefix and its nonempty suffix.
/// All destination nodes are admitted; split is the installed frontier node or NONE.
unsafe fn take_plain_foreign<'d>(
    input: &Header<storage::NonEmpty<resident::Shared<'d>>>,
    source: &mut Key,
    output: &Header<storage::NonEmpty<resident::Shared<'d>>>,
    selected: &Selection<'d>,
    split: slots::Index,
) -> ends::Exclusive<slots::Index> {
    let mut links = if split == slots::Index::NONE {
        ends::Exclusive::empty()
    } else {
        unsafe { ends::Exclusive::from_ends(split, split) }
    };
    unsafe {
        suffix(
            input,
            source,
            selected.next,
            selected.remaining,
            selected.prefix.len.get(),
            selected.prefix.resident - selected.frontier_resident,
            None,
        )
    };
    if selected.full_nodes != 0 {
        let reserve = unsafe {
            slots::Reserve::new(&output.nodes, capacity::Count::new(selected.full_nodes))
        };
        unsafe {
            reserve.move_through::<false>(&input.nodes, selected.first, selected.last, &mut links)
        };
    }
    links
}

impl<'d> Header<storage::NonEmpty<resident::Shared<'d>>> {
    /// # Safety
    /// input is a distinct live root. The sole keys own disjoint partitions;
    /// target belongs to self and source belongs to input. whole is the exact
    /// unchanged source length, and 0 < amount <= whole.
    /// EDGE is zero with an already retained target root, or one with an empty
    /// target and its disjoint uninitialized final root field.
    pub unsafe fn try_move_foreign<const EDGE: usize>(
        &self,
        target: &mut Key,
        input: &Self,
        source: &mut Key,
        amount: NonZero<usize>,
        whole: usize,
        root_slot: [&mut mem::MaybeUninit<raw::Owner<Self>>; EDGE],
    ) -> Result<(), segments::Error> {
        let left = target.state();
        if amount.get() == whole {
            let right = unsafe { source.occupied() };
            let added = unsafe { input.totals(&right) };
            let total = match &left {
                None => added,
                Some(left) => unsafe { self.totals(left) }.try_join(added)?,
            };
            unsafe {
                append::<_, _, 1, EDGE>(
                    self,
                    target,
                    left,
                    right,
                    [(input, capacity::Count::new(added.nodes.get()))],
                    root_slot,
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
                let edge = owner
                    .get_ref()
                    .owner()
                    .try_retain()
                    .map_err(segments::Error::Retain)?;
                Some((owner, edge, boundary.amount))
            }
        };
        let total = match &left {
            None => selected.prefix,
            Some(left) => unsafe { self.totals(left) }.try_join(selected.prefix)?,
        };
        self.nodes
            .check(capacity::Count::new(selected.prefix.nodes.get()))
            .map_err(segments::Error::SegmentCapacity)?;
        let donor = match left {
            Some(Occupied::Multi(index)) => Some(index),
            _ => None,
        };
        if total.nodes.get() > 1 && donor.is_none() {
            self.descriptors
                .check(capacity::Count::new(1))
                .map_err(segments::Error::ChainCapacity)?;
        }
        if const { EDGE != 0 } {
            root_slot[0].write(self.try_hold().map_err(segments::Error::Retain)?);
        }
        let split = match cut {
            None => slots::Index::NONE,
            Some((owner, edge, amount)) => unsafe {
                let value = owner.split_retained(amount, edge);
                slots::Vacant::insert_one(&self.nodes, value).into_index()
            },
        };
        let moved = unsafe { take_plain_foreign(input, source, self, &selected, split) };
        unsafe { append_links::<_, _, false>(self, target, left.as_ref(), moved, total, donor) };
        Ok(())
    }
}

/// # Safety
/// offset is strictly below this unchanged source's length. Every target sum
/// fits the original outstanding admission.
pub unsafe fn pop_prefix<const N: usize>(
    source: &mut Data<'_, (), std::convert::Infallible>,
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
                    let descriptor = unsafe { input.descriptors.value(index) };
                    let head = descriptor.links.head_raw();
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
                hold::add(target, len, resident, 1);
            }
        }
        released.0 += resident;
        released.1 += 1;
    }
}

// root and output name fields of the same exclusively borrowed State::Plain.
// index is that key's live Multi descriptor and len is its unchanged head span.
unsafe fn pop_plain<'d, R: Copy>(
    root: *mut raw::Owner<Header<storage::NonEmpty<resident::Shared<'d>>>>,
    output: *mut State<'d, (), R>,
    index: slots::Index,
    len: usize,
) -> usize {
    let input = unsafe { (*root).get() };
    let descriptor = unsafe { &mut *input.descriptors.value_ptr(index) };
    let head = descriptor.links.head_raw();
    let stored = unsafe { input.nodes.value(head) };
    let resident = buffer::Residency::resident(stored);
    let _owner = unsafe { ptr::read(stored.get_ref().owner()) };
    if descriptor.totals.nodes.get() == 2 {
        let tail = descriptor.links.tail_raw();
        drop(unsafe { input.descriptors.detached(index) });
        drop(unsafe { slots::Vacant::detached(&input.nodes, head) });
        let remaining = unsafe { input.nodes.take::<_, true>(tail) };
        let original = unsafe { ptr::read(root) };
        unsafe {
            ptr::write(
                output,
                State::Contiguous {
                    owner: remaining,
                    inline: (),
                },
            )
        };
        drop(original);
    } else {
        unsafe { descriptor.remove_front(input.nodes.next(head), len, resident) };
        drop(unsafe { slots::Vacant::detached(&input.nodes, head) });
    }
    resident
}

/// # Safety
/// len is this unchanged Data's first-span length, or zero if empty.
/// Every target sum fits the original outstanding admission.
pub unsafe fn pop_front<const N: usize>(
    source: &mut Option<Data<'_, (), impl Copy>>,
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
            if owner.pop_front() {
                if N != 0 && owner.resident() != 0 {
                    for target in targets {
                        hold::add(target, len, 0, 0);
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
                let _owner = unsafe { ptr::read(stored.get_ref().owner()) };
                drop(unsafe { slots::Vacant::detached(&input.nodes, index) });
                let _root = unsafe { ptr::read(root) };
                unsafe { ptr::write(output, None) };
                resident
            }
            Occupied::Multi(index) => unsafe { pop_plain(ptr::from_mut(root), state, index, len) },
        },
        State::Ranged { root, key, ranges } => {
            let ranges = *ranges;
            let input = unsafe { &*ptr::from_ref(root.get()) };
            let (head, descriptor) = match unsafe { key.occupied() } {
                Occupied::Single(index) => (index, None),
                Occupied::Multi(index) => {
                    let head = unsafe { input.descriptors.value(index) }.links.head_raw();
                    (head, Some(index))
                }
            };
            let resident = match unsafe { &mut *input.nodes.value_ptr(head) } {
                Part::Contiguous(owner) => {
                    let resident = buffer::Residency::resident(owner);
                    let _owner = unsafe { ptr::read(owner.get_ref().owner()) };
                    unsafe { retire_ranged(root, output, descriptor, head, len, resident, ranges) };
                    resident
                }
                Part::Ranges(owner, _) => {
                    if owner.pop_front() {
                        let resident = if N == 0 { 0 } else { owner.resident() };
                        match descriptor {
                            None => {
                                let original = unsafe { ptr::read(root) };
                                drop(unsafe { write_node(input, head, output, ranges) });
                                drop(original);
                            }
                            Some(index) => {
                                let row = unsafe { &mut *input.descriptors.value_ptr(index) };
                                row.totals.logical =
                                    unsafe { NonZero::new_unchecked(row.totals.logical.get() - 1) };
                                row.totals.len =
                                    unsafe { NonZero::new_unchecked(row.totals.len.get() - len) };
                            }
                        }
                        if resident != 0 {
                            for target in targets {
                                hold::add(target, len, 0, 0);
                            }
                        }
                        return 0;
                    }
                    let resident = owner.resident();
                    let _owner = unsafe { ptr::read(&owner.owner) };
                    unsafe { retire_ranged(root, output, descriptor, head, len, resident, ranges) };
                    resident
                }
            };
            resident
        }
    };
    if N != 0 && resident != 0 {
        for target in targets {
            hold::add(target, len, resident, 1);
        }
    }
    resident
}

// root is the root field of this same original State::Ranged, exclusively
// borrowed by the caller. Its original head destruction was moved out and is
// kept alive until return. No field reference is passed across parent writes.
unsafe fn retire_ranged<'d, R: Copy>(
    root: *mut raw::Owner<Header<Part<'d>, NonZero<u32>>>,
    output: *mut Option<Data<'d, (), R>>,
    descriptor: Option<slots::Index>,
    head: slots::Index,
    len: usize,
    resident: usize,
    ranges: R,
) {
    let input = unsafe { (*root).get() };
    match descriptor {
        None => {
            let original = unsafe { ptr::read(root) };
            unsafe { ptr::write(output, None) };
            drop(unsafe { slots::Vacant::detached(&input.nodes, head) });
            drop(original);
        }
        Some(index) => {
            let row = unsafe { &mut *input.descriptors.value_ptr(index) };
            let after = unsafe { input.nodes.next(head) };
            if row.totals.nodes.get() == 2 {
                drop(unsafe { slots::Vacant::detached(&input.nodes, head) });
                drop(unsafe { input.descriptors.detached(index) });
                let original = unsafe { ptr::read(root) };
                drop(unsafe { write_node(input, after, output, ranges) });
                drop(original);
            } else {
                drop(unsafe { slots::Vacant::detached(&input.nodes, head) });
                row.totals.logical =
                    unsafe { NonZero::new_unchecked(row.totals.logical.get() - 1) };
                unsafe { row.remove_front(after, len, resident) };
            }
        }
    }
}

impl<'d, I: Copy, R: Copy> Data<'d, I, R> {
    pub fn next_part(input: &mut Option<Self>) -> Option<Part<'d, R>> {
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
                        let row = unsafe { &mut *input.descriptors.value_ptr(index) };
                        let head = row.links.head_raw();
                        let next = unsafe { input.nodes.next(head) };
                        let owner = unsafe { input.nodes.take::<_, true>(head) };
                        if row.totals.nodes.get() == 2 {
                            drop(unsafe { input.descriptors.detached(index) });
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
                        let row = unsafe { &mut *input.descriptors.value_ptr(index) };
                        let head = row.links.head_raw();
                        let next = unsafe { input.nodes.next(head) };
                        let part = unsafe { input.nodes.take::<_, true>(head) };
                        if row.totals.nodes.get() == 2 {
                            drop(unsafe { input.descriptors.detached(index) });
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

// The caller admitted the complete byte extent and owns this decoded key.
pub(super) unsafe fn copy_whole<'d>(
    root: &Header<storage::NonEmpty<resident::Shared<'d>>>,
    key: &mut Key,
    original: Occupied,
    mut output: *mut u8,
) {
    *key = Key::EMPTY;
    match original {
        Occupied::Single(index) => {
            let owner = unsafe { root.nodes.detached(index) };
            let bytes = owner.get().as_ref();
            unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), output, bytes.len()) };
        }
        Occupied::Multi(index) => {
            let descriptor = unsafe { root.descriptors.detached(index) };
            let nodes =
                unsafe { slots::Drain::new(&root.nodes, descriptor.get().links.head_raw()) };
            for owner in nodes {
                let bytes = owner.get().as_ref();
                unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), output, bytes.len()) };
                output = unsafe { output.add(bytes.len()) };
            }
            drop(descriptor);
        }
    }
}

/// # Safety
/// page contains at least one admitted range. Its bytes and source remain unchanged.
pub unsafe fn try_page<'a, 'd, N: buffer::raw::Length, E>(
    source: &mut Option<Data<'d>>,
    page: buffer::hold::ranges::Set<'a, &mut storage::Owned, N>,
) -> Result<
    buffer::Input<
        (
            Option<Data<'d>>,
            crate::base::Either<
                storage::NonEmpty<resident::Shared<'d>>,
                buffer::Input<raw::Owner<ranges::Header<'d>>, &'a [(N, N)]>,
            >,
        ),
        (NonZero<usize>, NonZero<u32>, NonZero<u32>),
    >,
    E,
>
where
    E: From<crate::alloc::Error> + From<assembly::Error>,
{
    let (page, spans, len) = page.into_parts();
    let len = unsafe { NonZero::new_unchecked(len) };
    // SAFETY: this nonempty Set admitted the complete u32 range count.
    let logical = unsafe { NonZero::new_unchecked(spans.len() as u32) };
    let last = if logical.get() == 1 {
        // SAFETY: the Set admitted this sole nonempty range.
        let &(start, end) = unsafe { &*spans.as_ptr() };
        let mut owner = resident::Shared::from(mem::take(page).freeze());
        unsafe {
            buffer::bytes::scope::raw::project(&mut owner, start.into_usize()..end.into_usize())
        };
        crate::base::Either::Left(unsafe { storage::NonEmpty::assume(owner) })
    } else {
        let owner = ranges::Header::try_freeze(page)?;
        // SAFETY: freezing preserves this Set's origin and every admitted range.
        crate::base::Either::Right(unsafe { buffer::Input::from_parts(owner, spans) })
    };
    let prior: Totals<NonZero<u32>> = match source.as_ref() {
        None => {
            // SAFETY: this nonempty Set admitted its positive exact byte sum.
            let proof = (len, logical, NonZero::<u32>::MIN);
            // SAFETY: only the final page contributes to these admitted totals.
            return Ok(unsafe { buffer::Input::from_parts((None, last), proof) });
        }
        Some(source) => match &source.state {
            State::Contiguous { owner, .. } => Totals::<()>::inline(owner).into(),
            State::Ranges { owner, .. } => Totals::ranges(owner),
            State::Plain { root, key } => unsafe { root.get().totals(&key.occupied()) }.into(),
            State::Ranged { root, key, .. } => unsafe { root.get().totals(&key.occupied()) },
        },
    };
    let resident = match &last {
        crate::base::Either::Left(owner) => buffer::Residency::resident(owner),
        crate::base::Either::Right(input) => {
            buffer::Residency::resident(input.source.get().source())
        }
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
    Ok(unsafe { buffer::Input::from_parts(source, proof) })
}

impl<'a, 'd, N: buffer::raw::Length>
    buffer::Input<
        (
            Option<Data<'d>>,
            crate::base::Either<
                storage::NonEmpty<resident::Shared<'d>>,
                buffer::Input<raw::Owner<ranges::Header<'d>>, &'a [(N, N)]>,
            >,
        ),
        (NonZero<usize>, NonZero<u32>, NonZero<u32>),
    >
{
    pub fn len(&self) -> usize {
        self.proof.0.get()
    }
    pub fn count(&self) -> segments::Count {
        segments::Count::new(self.proof.1.get())
    }
    pub fn part_count(&self) -> segments::Count {
        segments::Count::new(self.proof.2.get())
    }
}
