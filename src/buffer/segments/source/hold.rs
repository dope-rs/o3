use std::{iter, mem};

use super::{Part, Source, State, ranges};
use crate::buffer::{self, hold::Charge, resident, storage::{NonEmpty, backing}};
use crate::depot::arena::linked::{self, slots};

pub(super) enum Group<'a, 'd> {
    Contiguous(&'a NonEmpty<resident::Shared<'d>>),
    Ranges(&'a ranges::Owned<'d>),
}

enum Groups<'a, 'd> {
    One(Option<Group<'a, 'd>>),
    Prepared(linked::Iter<'a, NonEmpty<resident::Shared<'d>>>),
    Mixed(linked::Iter<'a, Part<'d>>),
}

impl<'a, 'd> Iterator for Groups<'a, 'd> {
    type Item = Group<'a, 'd>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::One(group) => group.take(),
            Self::Prepared(owners) => Some(Group::Contiguous(owners.next()?)),
            Self::Mixed(parts) => Some(Group::from(parts.next()?)),
        }
    }
}

impl iter::FusedIterator for Groups<'_, '_> {}

enum Request<'a, 'view, 'd> {
    Source(&'a Source<'d>),
    Backing(&'a backing::View<'view, 'd>),
}

impl Request<'_, '_, '_> {
    fn contains(&self, response: &backing::View<'_, '_>) -> bool {
        match self {
            Self::Source(source) => source.contains(response),
            Self::Backing(backing) => backing.contains(response),
        }
    }
}

impl<'a, 'd> From<&'a Part<'d>> for Group<'a, 'd> {
    fn from(part: &'a Part<'d>) -> Self {
        match part {
            Part::Contiguous(owner) => Self::Contiguous(owner),
            Part::Ranges(owner) => Self::Ranges(owner),
        }
    }
}

impl<'a, 'd> From<&'a NonEmpty<resident::Shared<'d>>> for Group<'a, 'd> {
    fn from(owner: &'a NonEmpty<resident::Shared<'d>>) -> Self {
        Self::Contiguous(owner)
    }
}

impl Group<'_, '_> {
    pub(super) fn charge(self, total: &mut Charge) {
        let (logical, resident) = match self {
            Self::Contiguous(owner) => (owner.len().get(), buffer::Residency::resident(owner)),
            Self::Ranges(owner) => (owner.len(), owner.resident()),
        };
        if resident != 0 {
            // Every group retains at least one nonempty admitted logical span.
            add(total, logical, resident, 1);
        }
    }

    fn contains(self, response: &backing::View<'_, '_>) -> bool {
        match self {
            Self::Contiguous(owner) => match owner.get_ref().backing() {
                Some(backing) => backing.contains(response),
                None => false,
            },
            Self::Ranges(owner) => {
                let Some(backing) = owner.backing() else { return false; };
                let Some(response) = backing.range(response) else { return false; };
                for index in owner.first..owner.end {
                    // SAFETY: this immutable group retains every index in its clipped extent.
                    let (start, end) = unsafe { owner.span(index) };
                    if start as usize <= response.start && response.end <= end as usize {
                        return true;
                    }
                }
                false
            }
        }
    }

    fn linked(self, request: &Request<'_, '_, '_>, total: &mut Charge) {
        let (logical, resident) = match self {
            Self::Contiguous(owner) => {
                let Some(backing) = owner.get_ref().backing() else { return; };
                if !request.contains(&backing) { return; }
                (backing.len(), backing.resident())
            }
            Self::Ranges(owner) => {
                let Some(backing) = owner.backing() else { return; };
                let mut logical = 0;
                for index in owner.first..owner.end {
                    // SAFETY: this immutable group retains the original admitted range origin.
                    let (start, end) = unsafe { owner.span(index) };
                    let span = unsafe { backing.project(start, end) };
                    if request.contains(&span) {
                        logical += span.len();
                    }
                }
                (logical, backing.resident())
            }
        };
        if logical != 0 && resident != 0 {
            add(total, logical, resident, 1);
        }
    }
}

pub(super) fn add(total: &mut Charge, logical: usize, resident: usize, owners: usize) {
    // The owning source or caller retains admission for these complete component sums.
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
    // The exhausted cursor retains no value or return obligation.
    mem::forget(nodes);
}

impl<'d> Source<'d> {
    fn groups(&self) -> Groups<'_, 'd> {
        match &self.state {
            State::Empty => Groups::One(None),
            State::Contiguous(owner) => Groups::One(Some(Group::Contiguous(owner))),
            State::Ranges(owner) => Groups::One(Some(Group::Ranges(owner))),
            State::Prepared(partition) => {
                // SAFETY: this immutable Source retains this exact typed partition.
                Groups::Prepared(unsafe { partition.parts_from(partition.head()) })
            }
            State::Node(chain) => Groups::One(Some(Group::from(chain.front()))),
            State::Mixed(chain) => {
                // SAFETY: the immutable Source retains this exact linked partition.
                Groups::Mixed(unsafe { chain.parts_from(chain.head()) })
            }
        }
    }

    pub fn contains(&self, response: &backing::View<'_, '_>) -> bool {
        for group in self.groups() {
            if group.contains(response) {
                return true;
            }
        }
        false
    }

    /// Charges linked logical spans once per actual response retention edge.
    pub fn linked_source(&self, request: &Source<'_>) -> Charge {
        self.linked(Request::Source(request))
    }

    /// Charges spans wholly contained by this live request backing.
    pub fn linked_backing(&self, request: &backing::View<'_, '_>) -> Charge {
        self.linked(Request::Backing(request))
    }

    fn linked(&self, request: Request<'_, '_, '_>) -> Charge {
        let mut total = Charge::default();
        for group in self.groups() {
            group.linked(&request, &mut total);
        }
        total
    }
}

impl From<&Source<'_>> for Charge {
    fn from(source: &Source<'_>) -> Self {
        let mut total = Self::default();
        for group in source.groups() {
            group.charge(&mut total);
        }
        total
    }
}

pub(super) mod raw {
    use super::{Charge, Group, Source, State};
    use crate::mem::slot;
    use std::ptr;

    /// # Safety
    /// Every component sum of total and this source's remaining charge must fit usize.
    pub unsafe fn release(source: slot::Occupied<'_, Source<'_>>, total: &mut Charge) {
        let mut place = source.into_uninit();
        // SAFETY: the consumed initialized owner retains its exact source without a later destructor.
        let source = unsafe { place.get_mut().assume_init_mut() };
        match &mut source.state {
            State::Empty => {}
            State::Contiguous(owner) => {
                Group::Contiguous(owner).charge(total);
                // SAFETY: this source transfers this field's destruction at its original address.
                unsafe { ptr::drop_in_place(owner) };
            }
            State::Ranges(owner) => {
                Group::Ranges(owner).charge(total);
                // SAFETY: this source transfers this field's destruction at its original address.
                unsafe { ptr::drop_in_place(owner) };
            }
            // SAFETY: the consumed source permits no later access or Drop of these fields.
            State::Prepared(partition) => unsafe { partition.release(total) },
            State::Node(chain) => unsafe { chain.release(total) },
            State::Mixed(chain) => unsafe { chain.release(total) },
        }
    }
}
