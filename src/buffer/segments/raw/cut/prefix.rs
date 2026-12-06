use crate::{
    buffer::{self, hold::Charge, resident, segments, storage},
    depot::{
        arena::linked::{self, fifo::ends},
        capacity,
    },
};
use std::num::NonZero;

pub(in crate::buffer::segments::raw) struct Selection<'d> {
    pub(in crate::buffer::segments::raw) prefix: Prefix,
    pub(in crate::buffer::segments::raw) boundary: Option<Boundary<'d>>,
}

pub(in crate::buffer::segments::raw) struct Prefix {
    pub(in crate::buffer::segments::raw) first: linked::raw::Index,
    pub(in crate::buffer::segments::raw) last: linked::raw::Index,
    pub(in crate::buffer::segments::raw) next: linked::raw::Index,
    pub(in crate::buffer::segments::raw) taken: u32,
    pub(in crate::buffer::segments::raw) total: segments::raw::Totals,
    pub(in crate::buffer::segments::raw) rest: NonZero<u32>,
    pub(in crate::buffer::segments::raw) edge_mem: usize,
}

pub(in crate::buffer::segments::raw) struct Boundary<'d> {
    source: *mut segments::raw::Run<'d>,
    amount: NonZero<usize>,
}

impl Boundary<'_> {
    /// # Safety
    /// This is the original owner's unchanged strict prefix under its exclusive loan.
    pub(in crate::buffer::segments::raw) unsafe fn discard(self) {
        unsafe { storage::raw::consume(&mut *self.source, self.amount) };
    }
}

impl Prefix {
    pub(in crate::buffer::segments::raw) unsafe fn suffix(
        &self,
        root: &segments::raw::Plain<'_>,
        key: &mut segments::raw::Key,
        donor: Option<linked::raw::Index>,
    ) {
        unsafe {
            Self::update(
                root,
                key,
                self.next,
                self.rest,
                self.total.len.get(),
                self.total.resident - self.edge_mem,
                donor,
            )
        }
    }

    pub(in crate::buffer::segments::raw) unsafe fn publish(
        &self,
        root: &segments::raw::Plain<'_>,
        split: linked::raw::Index,
        row: Option<linked::raw::Index>,
    ) -> segments::raw::Key {
        unsafe { root.nodes.set_next(self.last, split) };
        let tail = if split == linked::raw::Index::NONE {
            self.last
        } else {
            split
        };
        let links = unsafe { ends::Exclusive::from_ends(self.first, tail) };
        unsafe { root.publish(links, self.total, row) }
    }
}

impl<'d> Selection<'d> {
    pub(in crate::buffer::segments::raw) unsafe fn new<const N: usize>(
        root: &segments::raw::Plain<'d>,
        key: &segments::raw::Key,
        amount: NonZero<usize>,
    ) -> (Selection<'d>, [Charge; N]) {
        let mut charge = [Charge::default(); N];
        let (before, first) = match unsafe { key.occupied() } {
            segments::raw::Occupied::Single(index) => {
                let owner = unsafe { &mut *root.nodes.value_ptr(index) };
                let resident = buffer::Residency::resident(owner);
                if N == 1 {
                    for item in &mut charge {
                        *item = Charge::from_owner(amount.get(), resident);
                    }
                }
                let prefix = segments::raw::Totals {
                    nodes: NonZero::<u32>::MIN,
                    logical: (),
                    len: amount,
                    resident,
                };
                return (
                    Selection {
                        prefix: Prefix {
                            first: index,
                            last: linked::raw::Index::NONE,
                            next: index,
                            taken: 0,
                            total: prefix,
                            rest: NonZero::<u32>::MIN,
                            edge_mem: resident,
                        },
                        boundary: Some(Boundary {
                            source: owner,
                            amount,
                        }),
                    },
                    charge,
                );
            }
            segments::raw::Occupied::Multi(index) => {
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
        let prefix = segments::raw::Totals {
            nodes,
            logical: (),
            len: amount,
            resident: retained + edge_mem,
        };
        (
            Selection {
                prefix: Prefix {
                    first,
                    last,
                    next,
                    taken,
                    total: prefix,
                    rest,
                    edge_mem,
                },
                boundary,
            },
            charge,
        )
    }
}

impl Prefix {
    pub(in crate::buffer::segments::raw) unsafe fn retire<T>(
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
}

impl<'d> Selection<'d> {
    pub(in crate::buffer::segments::raw) unsafe fn discard(
        self,
        root: &segments::raw::Plain<'d>,
        key: &mut segments::raw::Key,
    ) {
        if let Some(boundary) = self.boundary {
            unsafe { boundary.discard() };
        }
        unsafe { self.prefix.suffix(root, key, None) };
        unsafe {
            Prefix::retire(
                &root.nodes,
                self.prefix.first,
                self.prefix.last,
                self.prefix.taken,
            )
        };
    }
}

impl Prefix {
    /// # Safety
    /// The distinct roots retain this unchanged proper prefix and its nonempty suffix.
    /// All output nodes are admitted; split is the installed frontier node or NONE.
    pub(in crate::buffer::segments::raw) unsafe fn transfer<'d>(
        &self,
        input: &segments::raw::Plain<'d>,
        source: &mut segments::raw::Key,
        output: &segments::raw::Plain<'d>,
        split: linked::raw::Index,
    ) -> ends::Exclusive<linked::raw::Index> {
        let mut links = if split == linked::raw::Index::NONE {
            ends::Exclusive::empty()
        } else {
            unsafe { ends::Exclusive::from_ends(split, split) }
        };
        unsafe { self.suffix(input, source, None) };
        if self.taken != 0 {
            let reserve = unsafe {
                linked::raw::Reserve::new(&output.nodes, capacity::Count::new(self.taken))
            };
            unsafe {
                reserve.move_through::<false>(&input.nodes, self.first, self.last, &mut links)
            };
        }
        links
    }
}

pub(in crate::buffer::segments::raw) struct Split<'d> {
    pub(in crate::buffer::segments::raw) boundary: Boundary<'d>,
    edge: resident::State<'d>,
}

impl<'d> Boundary<'d> {
    pub(in crate::buffer::segments::raw) fn retain(self) -> Result<Split<'d>, segments::Error> {
        let owner = unsafe { &*self.source };
        let edge = buffer::raw::Retain::try_retain(owner.as_inner().owner())
            .map_err(segments::Error::Retain)?;
        Ok(Split {
            boundary: self,
            edge,
        })
    }
}

impl<'d> Split<'d> {
    pub(in crate::buffer::segments::raw) fn take(self) -> segments::raw::Run<'d> {
        unsafe { storage::raw::split(&mut *self.boundary.source, self.boundary.amount, self.edge) }
    }

    pub(in crate::buffer::segments::raw) unsafe fn insert(
        cut: Option<Self>,
        root: &segments::raw::Plain<'d>,
    ) -> linked::raw::Index {
        match cut {
            Some(split) => unsafe {
                linked::raw::Vacant::insert_one(&root.nodes, split.take()).into_index()
            },
            None => linked::raw::Index::NONE,
        }
    }
}

impl Prefix {
    pub(in crate::buffer::segments::raw) unsafe fn update(
        root: &segments::raw::Plain<'_>,
        key: &mut segments::raw::Key,
        head: linked::raw::Index,
        rest: NonZero<u32>,
        bytes: usize,
        resident: usize,
        donor: Option<linked::raw::Index>,
    ) {
        if let segments::raw::Occupied::Multi(index) = unsafe { key.occupied() } {
            if rest.get() > 1 {
                let row = unsafe { &mut *root.rows.value_ptr(index) };
                row.links = unsafe { ends::Exclusive::from_ends(head, row.links.tail_raw()) };
                row.totals.nodes = rest;
                row.totals.len = unsafe { NonZero::new_unchecked(row.totals.len.get() - bytes) };
                row.totals.resident -= resident;
                return;
            }
            if donor != Some(index) {
                drop(unsafe { linked::raw::Live::detached(&root.rows, index) });
            }
        }
        *key = segments::raw::Key::single(head);
    }
}
