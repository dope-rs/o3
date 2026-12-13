use std::{cell::Cell, mem::MaybeUninit, num::NonZero, task::Poll};

use crate::{
    alloc::{self, plane},
    base::{cell::region, num::bounded},
    depot::queue::pool::fair::credit::sealed::{
        ledger::{Accounts, Position},
        row::Authority,
        tree,
    },
    mem::credit::fair,
};

type Index = NonZero<u32>;
type Identity<'d> = region::Identity<'d>;
type Plan<K> = alloc::raw::Columns<Record<K>, MaybeUninit<tree::Node>, (), (), Index>;
type Table<K> = alloc::raw::Block<Plan<K>, Wait, (), Record<K>>;

#[repr(align(8))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Queued([u32; 2]);

impl Queued {
    pub(crate) const fn new(entries: bounded::raw::U32<1, 2>, resident: u32) -> Self {
        Self([entries.get(), resident])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tickets;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Busy,
    Queued { demand: [u32; 2] },
    Credit(fair::Cause<u32, 2>),
}

#[derive(Clone, Copy)]
struct Request<K> {
    amount: Queued,
    key: K,
}

enum Kind {
    Idle,
    Waiting,
    Granted,
}

struct Record<K> {
    request: MaybeUninit<Request<K>>,
    bypasses: MaybeUninit<u32>,
    kind: Kind,
}

impl<K> alloc::Blank for Record<K> {
    const BLANK: Self = Self {
        request: MaybeUninit::uninit(),
        bypasses: MaybeUninit::uninit(),
        kind: Kind::Idle,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortage {
    Entries,
    Resident { requested: u32, available: u32 },
    Storage { available: u32 },
}

#[derive(Default)]
struct Wait {
    tree: tree::State,
    next: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setup {
    Layout { stride: usize },
    Allocation(alloc::Exhausted),
}

pub struct WaitList<'d, K: Copy, A> {
    table: region::Value<Identity<'d>, Table<K>>,
    accounts: A,
    pending: Cell<bool>,
}

pub struct Selected<'g, 'd, K: Copy, S> {
    queue: &'g WaitList<'d, K, Accounts<S>>,
    index: Index,
    wait: &'g mut Wait,
    nodes: &'g mut [MaybeUninit<tree::Node>],
    record: &'g mut Record<K>,
    bypass: Option<&'g mut u32>,
    demand: [u32; 2],
}

fn offset(index: Index) -> usize {
    index.get() as usize - 1
}

fn fits([entries, resident]: [u32; 2], shared: [u32; 2]) -> bool {
    entries <= shared[0] && resident <= shared[1]
}

impl<'d, K: Copy, S> WaitList<'d, K, Accounts<S>> {
    pub fn try_bind(
        gate: &region::Token<Identity<'d>>,
        accounts: Accounts<S>,
    ) -> Result<Self, Setup> {
        let plan = Plan::<K>::try_new(*accounts.lanes.extent()).map_err(|alloc::Overflow| {
            Setup::Layout {
                stride: size_of::<Record<K>>() + size_of::<tree::Node>(),
            }
        })?;
        let table = alloc::raw::Uninit::try_new(plan)
            .map_err(Setup::Allocation)?
            .fill::<plane::Root>()
            .blank()
            .fill::<plane::Tail>()
            .blank()
            .finish(Wait::default());
        Ok(Self {
            table: gate.bind(table),
            accounts,
            pending: Cell::new(false),
        })
    }

    pub fn shared(&self, _: &region::Token<Identity<'d>>) -> [u32; 2] {
        self.accounts.shared.get()
    }

    pub fn is_pending(&self) -> bool {
        self.pending.get()
    }

    pub fn pick<'g>(
        &'g self,
        gate: &'g mut region::Token<Identity<'d>>,
    ) -> Option<Selected<'g, 'd, K, S>> {
        let shared = self.shared(gate);
        let (wait, rows, nodes) = gate.borrow_mut(&self.table).parts_mut();
        let selected = 'pick: {
            let Some(oldest) = (unsafe { wait.tree.oldest(nodes) }) else {
                break 'pick None;
            };
            let demand = unsafe { tree::State::demand(nodes, oldest) };
            if fits(demand, shared) {
                break 'pick Some((oldest, demand, None));
            }
            let bypasses = unsafe { rows.get_unchecked(offset(oldest)).bypasses.assume_init() };
            if bypasses >= self.accounts.lanes.extent().get() - 1 {
                break 'pick None;
            }
            unsafe { wait.tree.eligible(nodes, shared) }.map(|lane| {
                let need = unsafe { tree::State::demand(nodes, lane) };
                (lane, need, Some(oldest))
            })
        };
        let Some((index, demand, oldest)) = selected else {
            self.pending.set(false);
            return None;
        };
        let (record, bypass) = match oldest {
            Some(other) => {
                let [record, skipped] =
                    unsafe { rows.get_disjoint_unchecked_mut([offset(index), offset(other)]) };
                (record, Some(unsafe { skipped.bypasses.assume_init_mut() }))
            }
            None => (unsafe { rows.get_unchecked_mut(offset(index)) }, None),
        };
        Some(Selected {
            queue: self,
            index,
            wait,
            nodes,
            record,
            bypass,
            demand,
        })
    }
}

impl<K: Copy, S> Selected<'_, '_, K, S> {
    pub fn key(&self) -> K {
        unsafe { self.record.request.assume_init_ref().key }
    }

    pub fn commit<E>(self, woke: Result<(), E>) -> Result<(), E> {
        if let Some(count) = self.bypass {
            *count += 1;
        }
        let wait = self.wait;
        unsafe { wait.tree.remove(self.nodes, self.index) };
        self.queue.pending.set(!wait.tree.is_empty());
        let row = self.record;
        row.kind = if woke.is_ok() {
            let amount = unsafe { row.request.assume_init_ref().amount };
            let accounts = &self.queue.accounts;
            let balance = accounts.balance(Position(self.index));
            balance.debit(&accounts.shared, amount.0, self.demand);
            Kind::Granted
        } else {
            Kind::Idle
        };
        woke
    }
}

impl<'d, K: Copy, S> WaitList<'d, K, Accounts<S>> {
    pub(super) fn cancel(&self, position: Position, gate: &mut region::Token<Identity<'d>>) {
        let (wait, rows, nodes) = gate.borrow_mut(&self.table).parts_mut();
        let row = unsafe { rows.get_unchecked_mut(offset(position.0)) };
        match row.kind {
            Kind::Idle => return,
            Kind::Waiting => unsafe { wait.tree.remove(nodes, position.0) },
            Kind::Granted => {
                let accounts = &self.accounts;
                let amount = unsafe { row.request.assume_init_ref().amount.0 };
                accounts.balance(position).release(&accounts.shared, amount);
            }
        }
        row.kind = Kind::Idle;
        self.pending.set(!wait.tree.is_empty());
    }

    pub(super) fn poll_entry(
        &self,
        position: Position,
        gate: &mut region::Cells<Identity<'d>>,
        amount: Queued,
        key: K,
    ) -> Poll<Result<(), Tickets>>
    where
        K: Eq,
    {
        let (wait, rows, nodes) = gate.borrow_mut(&self.table).parts_mut();
        let index = position.0;
        let row = unsafe { rows.get_unchecked_mut(offset(index)) };
        let accounts = &self.accounts;
        let balance = accounts.balance(position);
        let shared = &accounts.shared;
        let request = Request { amount, key };
        let replaced = match row.kind {
            Kind::Idle => false,
            Kind::Waiting => {
                let old = unsafe { row.request.assume_init_mut() };
                if old.amount != amount {
                    *old = request;
                    unsafe { wait.tree.refresh(nodes, index, balance.demand(amount.0)) };
                } else if old.key != key {
                    old.key = key;
                } else {
                    return Poll::Pending;
                }
                self.pending.set(true);
                return Poll::Pending;
            }
            Kind::Granted => {
                let old = unsafe { row.request.assume_init_ref() };
                row.kind = Kind::Idle;
                if old.amount == amount && old.key == key {
                    return Poll::Ready(Ok(()));
                }
                balance.release(shared, old.amount.0);
                true
            }
        };
        let demand = balance.demand(amount.0);
        let empty = wait.tree.is_empty();
        if demand == [0; 2] || (empty && fits(demand, shared.get())) {
            balance.debit(shared, amount.0, demand);
            if replaced {
                self.pending.set(!empty);
            }
            return Poll::Ready(Ok(()));
        }
        self.pending.set(true);
        let ticket = if empty { 0 } else { wait.next };
        wait.next = ticket.checked_add(1).ok_or(Tickets)?;
        row.request.write(request);
        row.bypasses.write(0);
        row.kind = Kind::Waiting;
        unsafe { wait.tree.insert(nodes, index, demand, ticket) };
        Poll::Pending
    }
}

impl<'d, K: Copy, S> Authority<'d, S> for WaitList<'d, K, Accounts<S>> {
    fn accounts(&self) -> &Accounts<S> {
        &self.accounts
    }

    fn settle<const REFRESH: bool>(
        &self,
        position: Position,
        gate: &mut region::Cells<Identity<'d>>,
        amount: [u32; 2],
    ) {
        let (wait, rows, nodes) = gate.borrow_mut(&self.table).parts_mut();
        let row = unsafe { rows.get_unchecked(offset(position.0)) };
        let accounts = &self.accounts;
        let balance = accounts.balance(position);
        balance.release(&accounts.shared, amount);
        if REFRESH {
            if let Kind::Waiting = row.kind {
                let amount = unsafe { row.request.assume_init_ref().amount };
                unsafe {
                    wait.tree
                        .refresh(nodes, position.0, balance.demand(amount.0))
                };
            }
            self.pending.set(!wait.tree.is_empty());
        }
    }

    fn acquire(
        &self,
        position: Position,
        gate: &mut region::Cells<Identity<'d>>,
        amount: [u32; 2],
    ) -> Result<(), Admission> {
        let table = gate.borrow(&self.table);
        let row = unsafe { table.as_ref().get_unchecked(offset(position.0)) };
        if !matches!(row.kind, Kind::Idle) {
            return Err(Admission::Busy);
        }
        if table.state.tree.is_empty() {
            return self.accounts.acquire(position, gate, amount);
        }
        let balance = self.accounts.balance(position);
        let demand = balance.demand(amount);
        if demand != [0; 2] {
            return Err(Admission::Queued { demand });
        }
        balance.debit(&self.accounts.shared, amount, demand);
        Ok(())
    }
}
