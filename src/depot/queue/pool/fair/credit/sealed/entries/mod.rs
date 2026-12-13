use crate::{
    alloc::{self, array},
    base::num::bounded,
    depot::{
        self,
        arena::{
            linked::fifo::ends,
            slab::{self, entries::Exclusive, key},
        },
        capacity,
        queue::{
            links,
            pool::{
                self,
                fair::{Gate, credit::sealed::payload},
            },
        },
    },
    mem::{self, credit::fair::Cause},
};
use std::{cell, marker, num::NonZero, ops};

pub(in crate::depot::queue::pool::fair::credit) mod groups;
pub(in crate::depot::queue::pool::fair::credit) mod issues;
pub(in crate::depot::queue::pool::fair::credit) mod orders;
pub(in crate::depot::queue::pool::fair::credit) mod peers;

use groups::Group;

type Index = bounded::raw::U32<0, { u32::MAX / 2 - 1 }>;
type Store<T> = slab::Store<Member<T>>;
type Vacancy<'p, T> =
    slab::raw::Vacant<'p, Member<T>, (), { u32::MAX }, Exclusive, 1, false, false, true>;

struct Member<T> {
    value: T,
    next: Option<key::Handle>,
}

struct Row<H> {
    held: cell::Cell<[usize; 1]>,
    hooks: [links::Hook; 2],
    ends: ends::Cell<Option<key::Handle>>,
    depth: cell::Cell<capacity::Count>,
    payload: payload::Account,
    data: H,
}

pub struct Header<'d, H> {
    rows: array::raw::Block<Row<H>, NonZero<u32>, payload::Payloads>,
    shared: cell::Cell<[usize; 1]>,
    entries: cell::Cell<u32>,
    heads: [links::raw::Cycle; 2],
    domain: marker::PhantomData<*mut Gate<'d, 1>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Oversized {
    pub requested: NonZero<usize>,
    pub capacity: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Denied {
    IdentityExhausted,
    Full {
        len: capacity::Count,
        capacity: usize,
    },
    Capacity {
        lane: links::Index,
        cause: Cause<usize>,
    },
}

impl<H: Default> Header<'_, H> {
    fn try_new(
        plan: pool::Plan<NonZero<u32>>,
        payloads: payload::Payloads,
    ) -> Result<Self, alloc::Error> {
        let mut fill = array::raw::Fill::new(array::raw::Block::try_new(plan.lanes, payloads)?);
        let rows = loop {
            match fill.next() {
                ops::ControlFlow::Continue(vacant) => {
                    let index = NonZero::<u32>::MIN
                        .saturating_add(vacant.index() as u32)
                        .into();
                    fill = vacant.insert(Row {
                        held: cell::Cell::new([0]),
                        hooks: [index; 2].map(links::Hook::new),
                        ends: ends::Cell::empty(),
                        depth: cell::Cell::new(capacity::Count::EMPTY),
                        payload: payload::Account::new(),
                        data: H::default(),
                    });
                }
                ops::ControlFlow::Break(rows) => break rows,
            }
        };
        Ok(Self {
            rows,
            entries: cell::Cell::new(0),
            shared: cell::Cell::new([plan.shared() as usize]),
            heads: [const { links::raw::Cycle::new() }; 2],
            domain: marker::PhantomData,
        })
    }
}

impl<H> Header<'_, H> {
    pub(in crate::depot::queue::pool::fair::credit) fn payloads(&self) -> &payload::Payloads {
        self.rows.state()
    }

    pub(in crate::depot::queue::pool::fair::credit::sealed) unsafe fn balance(
        &self,
        index: links::Index,
    ) -> (&payload::Payloads, &payload::Account, &H) {
        let row = unsafe { self.rows.get_unchecked(index.get()) };
        (self.payloads(), &row.payload, &row.data)
    }

    pub fn advance(&self) -> Option<&H> {
        self.payloads().step(self)
    }

    pub fn has_pending(&self) -> bool {
        self.payloads().has_pending()
    }
}

unsafe impl<const P: usize, H> depot::raw::Hooks<P> for Header<'_, H> {
    unsafe fn hook_raw(&self, index: links::Index) -> &links::Hook {
        const { assert!(P < 2) };
        &unsafe { self.rows.get_unchecked(index.get()) }.hooks[P]
    }
}

struct Lane<'p, 'd, H> {
    accounts: &'p Header<'d, H>,
    index: links::Index,
}

impl<'p, 'd, H> Lane<'p, 'd, H> {
    fn activate(&self) {
        let row = self.row();
        if !self.index.is_linked(&row.hooks[0]) {
            unsafe { self.attach::<0>() };
            if row.held.get()[0] == 0 {
                unsafe { self.attach::<1>() };
            }
        }
    }

    fn deactivate(&self) {
        self.unlink::<0>();
        self.unlink::<1>();
    }

    fn row(&self) -> &'p Row<H> {
        unsafe { self.accounts.rows.get_unchecked(self.index.get()) }
    }

    unsafe fn attach<const P: usize>(&self) {
        let vacant = unsafe { links::raw::Detached::new(&self.row().hooks[P], self.index) };
        unsafe { self.accounts.heads[P].push::<P>(self.accounts, vacant) };
    }

    fn unlink<const P: usize>(&self) {
        if self.index.is_linked(&self.row().hooks[P]) {
            unsafe { self.accounts.heads[P].unlink::<false, P>(self.accounts, self.index) };
        }
    }

    fn try_acquire<const COMMIT: bool>(&self, count: usize) -> Result<(), Cause<usize>> {
        mem::raw::Amount::try_acquire::<COMMIT>(
            [count],
            &self.row().held,
            &self.accounts.shared,
            &[1],
        )
    }

    fn enter<const N: usize>(self, used: u32, amount: Group<N>) {
        self.unlink::<1>();
        self.accounts.entries.set(used + amount.get() as u32);
    }

    fn refund<const N: usize>(self, amount: Group<N>) {
        let row = self.row();
        let accounts = self.accounts;
        // SAFETY: the original reservation or one physical FIFO member owns this debit.
        let left = unsafe {
            <[usize; 1] as mem::raw::Amount<1, usize>>::refund_axis(
                amount.get(),
                &row.held.as_array_of_cells()[0],
                &accounts.shared.as_array_of_cells()[0],
                1,
            )
        };
        accounts
            .entries
            .set(accounts.entries.get() - amount.get() as u32);
        if left == 0 && self.index.is_linked(&row.hooks[0]) {
            unsafe { self.attach::<1>() };
        }
    }
}

struct Issuer<'g, 'd>(marker::PhantomData<&'g mut Gate<'d, 1>>);

impl<'g, 'd> Issuer<'g, 'd> {
    fn new(_: &'g mut Gate<'d, 1>) -> Self {
        Self(marker::PhantomData)
    }
}

impl<H> Row<H> {
    unsafe fn advance(&self, next: Option<key::Handle>) -> capacity::Count {
        unsafe { depot::raw::EndsPop::advance(&self.ends, next) };
        let depth = capacity::Count::new(self.depth.get().raw() - 1);
        self.depth.set(depth);
        depth
    }
}

impl Denied {
    fn refusal<T>(slots: &Store<T>, cause: slab::Vacancy) -> Self {
        match cause {
            slab::Vacancy::NoIdentity => Self::IdentityExhausted,
            slab::Vacancy::Full => Self::Full {
                len: slots.len(),
                capacity: slots.capacity(),
            },
        }
    }
}
