use crate::{
    buffer::{self, hold::Charge, resident, segments, storage::sealed},
    depot::{
        self,
        arena::linked::{self, fifo::ends},
    },
};
use std::{convert::Infallible, marker::PhantomData, num::NonZero, ptr::NonNull};

pub(in crate::buffer::segments::raw) struct Selection<'a, 'd> {
    pub(in crate::buffer::segments::raw) prefix: Prefix,
    pub(in crate::buffer::segments::raw) boundary: Option<Boundary<'a, 'd>>,
}

pub(in crate::buffer::segments::raw) struct Prefix {
    pub(in crate::buffer::segments::raw) first: linked::raw::Index,
    pub(in crate::buffer::segments::raw) last: linked::raw::Index,
    pub(super) next: linked::raw::Index,
    pub(in crate::buffer::segments::raw) taken: u32,
    pub(in crate::buffer::segments::raw) total: segments::raw::Totals,
    pub(in crate::buffer::segments::raw) rest: NonZero<u32>,
    pub(in crate::buffer::segments::raw) row: linked::raw::Index,
    pub(in crate::buffer::segments::raw) edge_mem: usize,
}

pub(in crate::buffer::segments::raw) struct Boundary<'a, 'd> {
    source: NonNull<segments::raw::Run<'d>>,
    amount: NonZero<usize>,
    loan: PhantomData<&'a mut segments::raw::Run<'d>>,
}

impl<'a, 'd> Boundary<'a, 'd> {
    pub(super) fn contiguous(
        proper: segments::raw::Proper<&'a mut segments::raw::Data<'d, (), Infallible>>,
    ) -> Self {
        let segments::raw::State::Contiguous { owner, .. } = &mut proper.source.state else {
            unreachable!("state")
        };
        Self {
            source: NonNull::from(owner),
            amount: proper.amount,
            loan: PhantomData,
        }
    }

    pub(in crate::buffer::segments::raw) fn retain(self) -> Result<Split<'a, 'd>, segments::Error> {
        let owner = unsafe { self.source.as_ref() };
        let edge = buffer::raw::Retain::try_retain(owner.as_inner().owner())
            .map_err(segments::Error::Retain)?;
        Ok(Split {
            boundary: self,
            edge,
        })
    }

    /// # Safety
    /// This is the original owner's unchanged strict prefix under its exclusive loan.
    pub(super) unsafe fn discard(self) {
        let mut source = self.source;
        let owner = unsafe { source.as_mut() };
        unsafe { sealed::consume(owner, self.amount) };
    }
}

type Node<'r, 'd> =
    linked::raw::Live<segments::raw::Run<'d>, &'r linked::raw::Store<segments::raw::Run<'d>>>;

impl Prefix {
    pub(in crate::buffer::segments::raw) fn successor(&self) -> linked::raw::Index {
        self.next
    }

    /// # Safety
    /// The distinct roots retain this unchanged proper prefix and its nonempty suffix.
    pub(in crate::buffer::segments::raw) unsafe fn transfer<'d>(
        self,
        input: &segments::raw::Plain<'d>,
        source: &mut impl From<segments::raw::Live>,
        mut reserve: linked::raw::Reserve<
            segments::raw::Run<'d>,
            &linked::raw::Store<segments::raw::Run<'d>>,
        >,
        cut: Option<Split<'_, 'd>>,
    ) -> ends::Exclusive<linked::raw::Index> {
        let mut links = ends::Exclusive::empty();
        if let Some(split) = cut {
            let node = unsafe {
                linked::raw::Reserve::claim(
                    depot::raw::Proof::available(&mut reserve),
                    split.take(),
                )
            };
            unsafe { linked::raw::Live::append_ends(depot::raw::Proof::append(node, &mut links)) };
        }
        drop(unsafe { self.suffix(input, source) });
        if self.taken != 0 {
            unsafe {
                reserve.move_through::<false>(&input.nodes, self.first, self.last, &mut links)
            };
        }
        links
    }

    /// # Safety
    /// `key` exclusively owns this partition. The prefix has an admitted row
    /// and `split` is an optional grant from the same node store.
    pub(in crate::buffer::segments::raw) unsafe fn partition<'r, 'd>(
        self,
        root: &'r segments::raw::Plain<'d>,
        key: &mut impl From<segments::raw::Live>,
        split: Option<Node<'r, 'd>>,
    ) -> segments::raw::Live {
        let row = match unsafe { self.suffix(root, key) } {
            Some(row) => row,
            None => segments::raw::Row::Vacant(unsafe { linked::raw::Vacant::reserve(&root.rows) }),
        };
        unsafe { self.publish(root, split, row) }
    }

    unsafe fn suffix<'r, 'd>(
        &self,
        root: &'r segments::raw::Plain<'d>,
        key: &mut impl From<segments::raw::Live>,
    ) -> Option<segments::raw::Row<'r, ()>> {
        if self.rest.get() > 1 {
            let row = segments::raw::Claim(&root.rows, self.row).borrow();
            row.totals.nodes = self.rest;
            let len = row.totals.len.get() - self.total.len.get();
            row.totals.len = unsafe { NonZero::new_unchecked(len) };
            row.totals.resident -= self.total.resident - self.edge_mem;
            unsafe { segments::raw::Suffix::new(row, self.next) }.install();
            return None;
        }
        *key = segments::raw::Live::suffix(self).into();
        if self.row == linked::raw::Index::NONE {
            None
        } else {
            let row = segments::raw::Claim(&root.rows, self.row).live();
            Some(segments::raw::Row::Held(row))
        }
    }

    pub(in crate::buffer::segments::raw) unsafe fn single<'d>(
        self,
        root: &segments::raw::Plain<'d>,
        key: &mut impl From<segments::raw::Live>,
        cut: Option<Split<'_, 'd>>,
    ) -> segments::raw::Run<'d> {
        let owner = match cut {
            Some(split) => split.take(),
            None => segments::raw::Claim(&root.nodes, self.first).take(),
        };
        drop(unsafe { self.suffix(root, key) });
        owner
    }

    /// # Safety
    /// This prefix owns at least two nodes after installing split, and row space is admitted.
    pub(super) unsafe fn publish<'r, 'd>(
        self,
        root: &'r segments::raw::Plain<'d>,
        split: Option<Node<'r, 'd>>,
        row: segments::raw::Row<'r, ()>,
    ) -> segments::raw::Live {
        let (next, tail) = match split {
            Some(node) => {
                let index = unsafe { node.into_index() };
                (index, index)
            }
            None => (linked::raw::Index::NONE, self.last),
        };
        unsafe { root.nodes.set_next(self.last, next) };
        let value = segments::raw::Descriptor {
            links: unsafe { ends::Exclusive::from_ends(self.first, tail) },
            totals: self.total,
        };
        unsafe { segments::raw::Live::slot(row.publish(value)) }
    }
}

impl<'a, 'd> Selection<'a, 'd> {
    /// # Safety
    /// The caller owns the exact partition exclusively for 'a and admits a strict prefix.
    pub(in crate::buffer::segments::raw) unsafe fn new<const N: usize>(
        proper: segments::raw::Proper<segments::raw::Bound<'_, segments::raw::Run<'d>>>,
    ) -> (Self, [Charge; N]) {
        let segments::raw::Proper {
            source: bound,
            amount,
        } = proper;
        let mut charge = [Charge::default(); N];
        let root = bound.root;
        let (row, before, first) = match bound.entry() {
            segments::raw::Occupied::Single(member) => {
                let index = member.index();
                let source = unsafe { NonNull::new_unchecked(root.nodes.value_ptr(index)) };
                let owner = unsafe { source.as_ref() };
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
                            row: linked::raw::Index::NONE,
                            edge_mem: resident,
                        },
                        boundary: Some(Boundary {
                            source,
                            amount,
                            loan: PhantomData,
                        }),
                    },
                    charge,
                );
            }
            segments::raw::Occupied::Multi(member) => {
                let index = member.index();
                let row = member.get();
                (index, row.totals.nodes, row.links.head_raw())
            }
        };
        let mut next = first;
        let mut last = linked::raw::Index::NONE;
        let mut taken = 0u32;
        let mut retained = 0usize;
        let mut left = amount;
        let (boundary, edge_mem) = loop {
            let source = unsafe { NonNull::new_unchecked(root.nodes.value_ptr(next)) };
            let owner = unsafe { source.as_ref() };
            let len = owner.len().get();
            let resident = buffer::Residency::resident(owner);
            if N == 1 && resident != 0 {
                for item in &mut charge {
                    item.logical += left.get().min(len);
                    item.resident += resident;
                    item.owners += 1;
                }
            }
            if left.get() < len {
                break (
                    Some(Boundary {
                        source,
                        amount: left,
                        loan: PhantomData,
                    }),
                    resident,
                );
            }
            taken += 1;
            retained += resident;
            last = next;
            next = segments::raw::Claim(&root.nodes, next).next();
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
                    row,
                    edge_mem,
                },
                boundary,
            },
            charge,
        )
    }

    /// # Safety
    /// The source's exact selected frontier is still under its exclusive loan.
    pub(super) unsafe fn discard<'r>(
        self,
        root: &'r segments::raw::Plain<'d>,
        key: &mut impl From<segments::raw::Live>,
    ) -> Option<segments::raw::Detached<'r, segments::raw::Run<'d>>> {
        let Selection { prefix, boundary } = self;
        if let Some(boundary) = boundary {
            unsafe { boundary.discard() };
        }
        drop(unsafe { prefix.suffix(root, key) });
        if prefix.taken == 0 {
            None
        } else {
            unsafe { root.nodes.set_next(prefix.last, linked::raw::Index::NONE) };
            Some(segments::raw::Detached(&root.nodes, prefix.first))
        }
    }
}

pub(in crate::buffer::segments::raw) struct Split<'a, 'd> {
    boundary: Boundary<'a, 'd>,
    edge: resident::State<'d>,
}

impl<'a, 'd> Split<'a, 'd> {
    pub(in crate::buffer::segments::raw) fn take(self) -> segments::raw::Run<'d> {
        unsafe {
            sealed::split(
                &mut *self.boundary.source.as_ptr(),
                self.boundary.amount,
                self.edge,
            )
        }
    }
}
