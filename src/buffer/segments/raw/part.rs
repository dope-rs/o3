use crate::{
    alloc, base,
    buffer::{self, hold::Charge, resident, segments::ranges, storage},
    depot::arena::linked,
};
use std::{
    mem::{forget, take},
    num::NonZero,
    ptr,
};

#[derive(Debug)]
pub enum Part<'d, R: Copy = ()> {
    Contiguous(super::Run<'d>),
    Ranges(ranges::raw::Owned<'d>, R),
}

impl<'d> From<super::Run<'d>> for Part<'d> {
    fn from(owner: super::Run<'d>) -> Self {
        Self::Contiguous(owner)
    }
}

impl<R: Copy> buffer::Residency for Part<'_, R> {
    fn resident(&self) -> usize {
        match self {
            Self::Contiguous(owner) => buffer::Residency::resident(owner),
            Self::Ranges(owner, _) => buffer::Residency::resident(owner),
        }
    }
}

impl<R: Copy> super::Measure for Part<'_, R> {
    fn extent(&self) -> (NonZero<usize>, NonZero<u32>) {
        match self {
            Self::Contiguous(owner) => (owner.len(), NonZero::<u32>::MIN),
            Self::Ranges(owner, _) => (owner.len, owner.count()),
        }
    }
}

impl<R: Copy> Part<'_, R> {
    pub(super) fn first(&self) -> &[u8] {
        match self {
            Self::Contiguous(owner) => owner.as_ref(),
            Self::Ranges(owner, _) => owner.first(),
        }
    }
}

impl<'d> From<ranges::raw::Owned<'d>> for Part<'d> {
    fn from(owner: ranges::raw::Owned<'d>) -> Self {
        Self::Ranges(owner, ())
    }
}

pub(super) enum Group<'a, 'd, R: Copy = ()> {
    Contiguous(&'a super::Run<'d>),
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

impl<'a, 'd> From<&'a super::Run<'d>> for Group<'a, 'd> {
    fn from(owner: &'a super::Run<'d>) -> Self {
        Self::Contiguous(owner)
    }
}

impl<R: Copy> Group<'_, '_, R> {
    pub(super) fn extent(self) -> (usize, usize) {
        match self {
            Self::Contiguous(owner) => (owner.len().get(), buffer::Residency::resident(owner)),
            Self::Ranges(owner, _) => (owner.len.get(), buffer::Residency::resident(owner)),
        }
    }

    pub(super) fn charge(self, total: &mut Charge) {
        let (logical, resident) = self.extent();
        if resident != 0 {
            add_charge(total, logical, resident, 1);
        }
    }
}

pub(super) fn add_charge(total: &mut Charge, logical: usize, resident: usize, owners: usize) {
    total.logical_bytes += logical;
    total.resident_bytes += resident;
    total.owners += owners;
}

fn reclaim<'d, T>(mut nodes: linked::raw::Drain<'_, T>, total: &mut Charge)
where
    for<'a> Group<'a, 'd>: From<&'a T>,
{
    for node in nodes.by_ref() {
        Group::from(node.get()).charge(total);
    }
    forget(nodes);
}

pub(super) fn charge_key<'d, T, L>(held: &super::Held<T, L>, total: &mut Charge)
where
    for<'a> Group<'a, 'd>: From<&'a T>,
{
    let nodes = unsafe { linked::Iter::new(&held.root.nodes, super::Bound::from(held).head()) };
    for owner in nodes {
        Group::from(owner).charge(total);
    }
}

pub(super) unsafe fn release_key<'d, T, L>(held: &mut super::Held<T, L>, total: &mut Charge)
where
    for<'a> Group<'a, 'd>: From<&'a T>,
{
    let super::Held { root, key } = held;
    let input: &super::Header<T, L> = root;
    match key.decode() {
        super::Occupied::Single(index) => reclaim(
            unsafe { linked::raw::Drain::new(&input.nodes, index) },
            total,
        ),
        super::Occupied::Multi(index) => {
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

impl<'d, R: Copy> Part<'d, R> {
    pub fn next<I: Copy>(input: &mut Option<super::Data<'d, I, R>>) -> Option<Part<'d, R>> {
        let source = ptr::from_mut(input);
        let input = input.as_mut()?;
        let part = match &mut input.state {
            super::State::Contiguous { owner, .. } => Part::Contiguous(unsafe { ptr::read(owner) }),
            super::State::Ranges { owner, ranges } => {
                Part::Ranges(unsafe { ptr::read(owner) }, *ranges)
            }
            super::State::Plain(held) => {
                return Some(Part::Contiguous(unsafe { take_node(source, held) }));
            }
            super::State::Ranged(held, ranges) => {
                let proof = *ranges;
                return Some(match unsafe { take_node(source, held) } {
                    Part::Contiguous(owner) => Part::Contiguous(owner),
                    Part::Ranges(owner, ()) => Part::Ranges(owner, proof),
                });
            }
        };
        unsafe { ptr::write(source, None) };
        Some(part)
    }
}

/// # Safety
/// The source owns this nonempty key and root. The last node consumes both fields.
unsafe fn take_node<'d, T, L: super::Logical>(
    source: *mut Option<super::Data<'d, impl Copy, impl Copy>>,
    held: *mut super::Held<T, L>,
) -> T
where
    for<'a> Group<'a, 'd>: From<&'a T>,
{
    let root = unsafe { &raw const (*held).root };
    let key = unsafe { &raw mut (*held).key };
    let pool: &super::Header<T, L> = unsafe { &*root };
    match unsafe { (*key).decode() } {
        super::Occupied::Single(index) => {
            let owner = unsafe { pool.nodes.take::<_, true>(index) };
            let original = unsafe { ptr::read(root) };
            unsafe { ptr::write(source, None) };
            drop(original);
            owner
        }
        super::Occupied::Multi(index) => {
            let row = unsafe { &mut *pool.rows.value_ptr(index) };
            let head = row.links.head_raw();
            let next = unsafe { pool.nodes.next(head) };
            let owner = unsafe { pool.nodes.take::<_, true>(head) };
            if row.totals.nodes.get() == 2 {
                drop(unsafe { linked::raw::Live::detached(&pool.rows, index) });
                unsafe { *key = super::Live::single(next) };
            } else {
                let (count, len, resident) = match Group::from(&owner) {
                    Group::Contiguous(owner) => (
                        NonZero::<u32>::MIN,
                        owner.len(),
                        buffer::Residency::resident(owner),
                    ),
                    Group::Ranges(owner, ()) => {
                        (owner.count(), owner.len, buffer::Residency::resident(owner))
                    }
                };
                row.totals.logical = unsafe { row.totals.logical.remaining(count) };
                unsafe { row.remove_front(next, len.get(), resident) };
            }
            owner
        }
    }
}

impl<'d> Part<'d> {
    pub(super) unsafe fn freeze<'a, N: buffer::raw::Length>(
        page: &mut storage::Owned,
        spans: &'a [(N, N)],
        logical: NonZero<u32>,
    ) -> Result<super::Frozen<'a, 'd, N>, alloc::Error> {
        Ok(if logical.get() == 1 {
            // SAFETY: the Set admitted this sole nonempty range.
            let &(start, end) = unsafe { &*spans.as_ptr() };
            let mut owner = storage::Shared::<resident::State<'_>>::from(take(page).freeze());
            buffer::raw::Store::project(unsafe {
                buffer::raw::Input::from_parts(&mut owner, start.into_usize()..end.into_usize())
            });
            base::Either::Left(unsafe { storage::raw::present(owner) })
        } else {
            let owner = ranges::raw::Header::try_freeze(page)?;
            // SAFETY: freezing preserves this Set's origin and every admitted range.
            base::Either::Right(unsafe { buffer::raw::Input::from_parts(owner, spans) })
        })
    }
}
