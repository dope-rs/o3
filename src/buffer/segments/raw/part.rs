use crate::{
    alloc, base,
    buffer::{self, hold::Charge, resident, segments::ranges, storage},
    depot::arena::linked,
    mem,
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

impl<'d, R: Copy> Part<'d, R> {
    pub(super) fn count(&self) -> NonZero<u32> {
        match self {
            Self::Contiguous(_) => NonZero::<u32>::MIN,
            Self::Ranges(owner, _) => owner.count(),
        }
    }

    pub(super) fn len(&self) -> NonZero<usize> {
        match self {
            Self::Contiguous(owner) => owner.len(),
            Self::Ranges(owner, _) => owner.len,
        }
    }

    pub(super) fn resident(&self) -> usize {
        match self {
            Self::Contiguous(owner) => buffer::Residency::resident(owner),
            Self::Ranges(owner, _) => owner.resident(),
        }
    }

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
    pub(super) fn charge(self, total: &mut Charge) {
        let (logical, resident) = match self {
            Self::Contiguous(owner) => (owner.len().get(), buffer::Residency::resident(owner)),
            Self::Ranges(owner, _) => (owner.len.get(), owner.resident()),
        };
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
    while let Some(node) = nodes.next() {
        Group::from(node.get()).charge(total);
        drop(node);
    }
    forget(nodes);
}

pub(super) unsafe fn charge_key<'d, T, L>(
    root: &super::Header<T, L>,
    key: &super::Key,
    total: &mut Charge,
) where
    for<'a> Group<'a, 'd>: From<&'a T>,
{
    let nodes = unsafe { linked::Iter::new(&root.nodes, key.occupied().head(root)) };
    for owner in nodes {
        Group::from(owner).charge(total);
    }
}

pub(super) unsafe fn release_key<'d, T, L>(
    root: &mut mem::raw::Owner<super::Header<T, L>>,
    key: &super::Key,
    total: &mut Charge,
) where
    for<'a> Group<'a, 'd>: From<&'a T>,
{
    let input = root.get();
    match unsafe { key.occupied() } {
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
            super::State::Contiguous { owner, .. } => {
                let owner = unsafe { ptr::read(owner) };
                unsafe { ptr::write(source, None) };
                Part::Contiguous(owner)
            }
            super::State::Ranges { owner, ranges } => {
                let owner = unsafe { ptr::read(owner) };
                let ranges = *ranges;
                unsafe { ptr::write(source, None) };
                Part::Ranges(owner, ranges)
            }
            super::State::Plain { root, key } => {
                let input = root.get();
                let owner = match unsafe { key.occupied() } {
                    super::Occupied::Single(index) => {
                        let owner = unsafe { input.nodes.take::<_, true>(index) };
                        let original = unsafe { ptr::read(root) };
                        unsafe { ptr::write(source, None) };
                        drop(original);
                        owner
                    }
                    super::Occupied::Multi(index) => {
                        let row = unsafe { &mut *input.rows.value_ptr(index) };
                        let head = row.links.head_raw();
                        let next = unsafe { input.nodes.next(head) };
                        let owner = unsafe { input.nodes.take::<_, true>(head) };
                        if row.totals.nodes.get() == 2 {
                            drop(unsafe { linked::raw::Live::detached(&input.rows, index) });
                            *key = super::Key::single(next);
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
            super::State::Ranged { root, key, ranges } => {
                let proof = *ranges;
                let input = root.get();
                let part = match unsafe { key.occupied() } {
                    super::Occupied::Single(index) => {
                        let part = unsafe { input.nodes.take::<_, true>(index) };
                        let original = unsafe { ptr::read(root) };
                        unsafe { ptr::write(source, None) };
                        drop(original);
                        part
                    }
                    super::Occupied::Multi(index) => {
                        let row = unsafe { &mut *input.rows.value_ptr(index) };
                        let head = row.links.head_raw();
                        let next = unsafe { input.nodes.next(head) };
                        let part = unsafe { input.nodes.take::<_, true>(head) };
                        if row.totals.nodes.get() == 2 {
                            drop(unsafe { linked::raw::Live::detached(&input.rows, index) });
                            *key = super::Key::single(next);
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

impl<'d> Part<'d> {
    pub(super) unsafe fn freeze<'a, N: buffer::raw::Length>(
        page: &mut storage::Owned,
        spans: &'a [(N, N)],
        logical: NonZero<u32>,
    ) -> Result<
        base::Either<
            super::Run<'d>,
            buffer::raw::Input<mem::raw::Owner<ranges::raw::Header<'d>>, &'a [(N, N)]>,
        >,
        alloc::Error,
    > {
        Ok(if logical.get() == 1 {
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
        })
    }
}
