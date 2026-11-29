use std::mem;

use super::{Data, Part, State, head, pool::Header, ranges};
use crate::{
    buffer::{self, hold::Charge, resident, segments::key::Key, storage::NonEmpty},
    depot::arena::linked::{self, slots},
};

pub(super) enum Group<'a, 'd, R: Copy = ()> {
    Contiguous(&'a NonEmpty<resident::Shared<'d>>),
    Ranges(&'a ranges::Owned<'d>, R),
}

impl<'a, 'd> From<&'a Part<'d>> for Group<'a, 'd> {
    fn from(part: &'a Part<'d>) -> Self {
        match part {
            Part::Contiguous(owner) => Self::Contiguous(owner),
            Part::Ranges(owner, _) => Self::Ranges(owner, ()),
        }
    }
}

impl<'a, 'd> From<&'a NonEmpty<resident::Shared<'d>>> for Group<'a, 'd> {
    fn from(owner: &'a NonEmpty<resident::Shared<'d>>) -> Self {
        Self::Contiguous(owner)
    }
}

impl<R: Copy> Group<'_, '_, R> {
    pub(super) fn charge(self, total: &mut Charge) {
        let (logical, resident) = match self {
            Self::Contiguous(owner) => (owner.len().get(), buffer::Residency::resident(owner)),
            Self::Ranges(owner, _) => (owner.len(), owner.resident()),
        };
        if resident != 0 {
            add(total, logical, resident, 1);
        }
    }
}

pub(super) fn add(total: &mut Charge, logical: usize, resident: usize, owners: usize) {
    total.logical_bytes += logical;
    total.resident_bytes += resident;
    total.owners += owners;
}

pub(super) fn consume<'d, T>(mut nodes: slots::Drain<'_, T>, total: &mut Charge)
where
    for<'a> Group<'a, 'd>: From<&'a T>,
{
    while let Some(node) = nodes.next() {
        Group::from(node.get()).charge(total);
        drop(node);
    }
    mem::forget(nodes);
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

impl<I: Copy, R: Copy> From<&Data<'_, I, R>> for Charge {
    fn from(source: &Data<'_, I, R>) -> Self {
        let mut total = Self::default();
        match &source.state {
            State::Contiguous { owner, .. } => Group::<()>::Contiguous(owner).charge(&mut total),
            State::Ranges { owner, ranges } => Group::Ranges(owner, *ranges).charge(&mut total),
            State::Plain { root, key } => unsafe { charge_key(root.get(), key, &mut total) },
            State::Ranged { root, key, .. } => unsafe { charge_key(root.get(), key, &mut total) },
        }
        total
    }
}

pub(super) mod raw {
    use super::{Charge, Data, Group, Header, State};
    use crate::{
        buffer::segments::key::{Key, Occupied},
        depot::arena::linked::slots,
        mem::{raw, slot},
    };
    use std::ptr;

    /// # Safety
    /// Every component sum fits the original outstanding admission.
    pub unsafe fn release<I: Copy, R: Copy>(
        source: slot::Occupied<'_, Data<'_, I, R>>,
        total: &mut Charge,
    ) {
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

    unsafe fn release_key<'d, T, L>(
        root: &mut raw::Owner<Header<T, L>>,
        key: &Key,
        total: &mut Charge,
    ) where
        for<'a> Group<'a, 'd>: From<&'a T>,
    {
        let input = root.get();
        match unsafe { key.occupied() } {
            Occupied::Single(index) => {
                super::consume(unsafe { slots::Drain::new(&input.nodes, index) }, total)
            }
            Occupied::Multi(index) => {
                let descriptor = unsafe { input.descriptors.detached(index) };
                super::consume(
                    unsafe { slots::Drain::new(&input.nodes, descriptor.get().links.head_raw()) },
                    total,
                );
                drop(descriptor);
            }
        }
        unsafe { ptr::drop_in_place(root) };
    }
}
