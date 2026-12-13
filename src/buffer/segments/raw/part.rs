use crate::buffer::{self, hold::Charge, segments::ranges, storage};
use std::{
    mem::{MaybeUninit, forget},
    num::NonZero,
};

#[derive(Debug)]
pub enum Part<'d, R: Copy = ()> {
    Contiguous(super::Run<'d>),
    Ranges(ranges::Owned<'d>, R),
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
    pub(in crate::buffer::segments::raw) fn first(&self) -> storage::NonEmpty<&[u8]> {
        match self {
            Self::Contiguous(owner) => storage::NonEmpty::from_run(owner),
            Self::Ranges(owner, _) => storage::NonEmpty::from_range(owner),
        }
    }
}

impl<'d> From<ranges::Owned<'d>> for Part<'d> {
    fn from(owner: ranges::Owned<'d>) -> Self {
        Self::Ranges(owner, ())
    }
}

pub(super) fn charge(owner: &impl super::Measure, total: &mut Charge) {
    let resident = owner.resident();
    if resident != 0 {
        add_charge(total, owner.extent().0.get(), resident, 1);
    }
}

pub(in crate::buffer::segments::raw) fn add_charge(
    total: &mut Charge,
    logical: usize,
    resident: usize,
    owners: usize,
) {
    total.logical += logical;
    total.resident += resident;
    total.owners += owners;
}

pub(super) fn charge_key<'a, T: super::Measure, L>(
    held: &super::Held<T, L>,
    out: &'a mut MaybeUninit<Charge>,
) -> &'a mut Charge {
    let total = out.write(Charge::default());
    for owner in held.nodes() {
        charge(owner, total);
    }
    total
}

pub(super) fn release_key<T: super::Measure, L>(held: super::Held<T, L>, total: &mut Charge) {
    let (root, key) = held.into_parts();
    let input = &*root;
    match key.decode() {
        super::Occupied::Single(index) => {
            let node = super::Claim(&input.nodes, index).live();
            charge(node.get(), total);
        }
        super::Occupied::Multi(index) => {
            let row = super::Claim(&input.rows, index).live();
            let mut nodes = super::Detached(&input.nodes, row.get().links.head_raw()).drain();
            for node in nodes.by_ref() {
                charge(node.get(), total);
            }
            forget(nodes);
        }
    }
}

impl<'d, R: Copy> Part<'d, R> {
    pub fn next<I: Copy>(input: &mut Option<super::Data<'d, I, R>>) -> Option<Part<'d, R>> {
        Some(match input.take()?.state {
            super::State::Contiguous { owner, .. } => Part::Contiguous(owner),
            super::State::Ranges { owner, ranges } => Part::Ranges(owner, ranges),
            super::State::Plain(held) => {
                let (owner, tail) = unsafe { take_node(held) };
                *input = tail.map(|held| super::Data {
                    state: super::State::Plain(held),
                });
                Part::Contiguous(owner)
            }
            super::State::Ranged(held, ranges) => {
                let (part, tail) = unsafe { take_node(held) };
                *input = tail.map(|held| super::Data {
                    state: super::State::Ranged(held, ranges),
                });
                match part {
                    Part::Contiguous(owner) => Part::Contiguous(owner),
                    Part::Ranges(owner, ()) => Part::Ranges(owner, ranges),
                }
            }
        })
    }
}

/// # Safety
/// The source owns this nonempty key and root. The last node consumes both fields.
unsafe fn take_node<T: super::Measure, L: super::Logical>(
    mut held: super::Held<T, L>,
) -> (T, Option<super::Held<T, L>>) {
    let pool = &*held.root;
    match held.key.decode() {
        super::Occupied::Single(index) => {
            let owner = super::Claim(&pool.nodes, index).take();
            drop(held.into_parts());
            (owner, None)
        }
        super::Occupied::Multi(index) => {
            let row = super::Claim(&pool.rows, index).borrow();
            let head = row.links.head_raw();
            let member = super::Claim(&pool.nodes, head);
            let owner = if let Some(next) = member.successor(row) {
                let owner = member.take();
                let (len, count) = owner.extent();
                unsafe {
                    super::Suffix::new(row, next).removed(count, len.get(), owner.resident())
                }
                .advance();
                owner
            } else {
                held.key = super::Live::tail(row);
                drop(super::Claim(&pool.rows, index).live());
                member.take()
            };
            (owner, Some(held))
        }
    }
}
