use std::{cell::Cell, num::NonZero, task::Poll};

use crate::{
    depot::{
        arena::linked,
        queue::{
            links,
            pool::fair::credit::{Header, Portion},
        },
    },
    mem::{self, credit::fair, rc},
};

pub(in crate::depot::queue::pool::fair::credit) mod chains;
pub(in crate::depot::queue::pool::fair::credit) mod debit;
pub(in crate::depot::queue::pool::fair::credit) mod holds;
pub(in crate::depot::queue::pool::fair::credit) mod keys;
pub(in crate::depot::queue::pool::fair::credit) mod payment;

const END: u32 = u32::MAX;

type Item<D, A> = (D, fair::Value<A>);
type Live<'s, D, A> = linked::raw::Live<Item<D, A>, linked::raw::Borrow<'s, Item<D, A>, false>>;
type Parts<'a, H, T> = (
    Option<Portion<'a, H, T, false>>,
    Option<Portion<'a, H, T, true>>,
);

#[derive(Clone, Copy)]
enum Wait {
    Local(u32),
    Credit(u32, [usize; 3]),
}

struct Round {
    front: Cell<u32>,
    back: Cell<u32>,
    through: Cell<u32>,
    dirty: Cell<bool>,
}

pub struct Payloads {
    reserve: [usize; 3],
    shared: Cell<[usize; 3]>,
    limit: [usize; 3],
    chains: [Round; 3],
    next: Cell<usize>,
}

pub(super) struct Account {
    held: Cell<[usize; 3]>,
    waiting: Cell<Option<Wait>>,
    links: [Cell<u32>; 3],
}

impl Account {
    pub(super) const fn new() -> Self {
        Self {
            held: Cell::new([0; 3]),
            waiting: Cell::new(None),
            links: [const { Cell::new(END) }; 3],
        }
    }
}

impl Payloads {
    pub const fn new(reserve: [usize; 3], shared: [usize; 3], limit: [usize; 3]) -> Self {
        Self {
            reserve,
            shared: Cell::new(shared),
            limit,
            chains: [const {
                Round {
                    front: Cell::new(END),
                    back: Cell::new(END),
                    through: Cell::new(END),
                    dirty: Cell::new(false),
                }
            }; 3],
            next: Cell::new(0),
        }
    }

    pub fn has_pending(&self) -> bool {
        self.chains
            .iter()
            .any(|chain| chain.through.get() != END || chain.dirty.get())
    }
}

impl Account {
    fn arm<H>(
        &self,
        header: &Header<'_, H>,
        pool: &Payloads,
        lane: u32,
        amount: [usize; 3],
        first: Option<fair::Axis<3>>,
    ) -> Poll<()> {
        let held = self.held.as_array_of_cells();
        let spare = pool.shared.as_array_of_cells();
        let mut ready = Poll::Ready(());
        for axis in first.map_or(0, fair::Axis::index)..3 {
            if first != Some(fair::Axis::ALL[axis])
                && <[usize; 3] as mem::raw::Amount<3, usize>>::shared_need(
                    held[axis].get(),
                    pool.reserve[axis],
                    amount[axis],
                ) <= spare[axis].get()
            {
                continue;
            }
            ready = Poll::Pending;
            let chain = &pool.chains[axis];
            let tail = chain.back.get();
            if tail == lane || self.links[axis].get() != END {
                continue;
            }
            if tail == END {
                chain.front.set(lane);
            } else {
                let (_, previous, _) = unsafe { header.balance(links::Index::new_raw(tail)) };
                previous.links[axis].set(lane);
            }
            chain.back.set(lane);
        }
        ready
    }

    pub(super) fn clear(&self) {
        self.waiting.set(None);
    }

    fn cancel<'a, H>(&self, index: u32, wake: &'a H) -> Option<&'a H> {
        let (Wait::Credit(id, _) | Wait::Local(id)) = self.waiting.get()?;
        if id != index {
            return None;
        }
        self.clear();
        Some(wake)
    }
}

impl Payloads {
    pub(super) fn step<'a, H>(&self, header: &'a Header<'_, H>) -> Option<&'a H> {
        let mut axis = self.next.get();
        for _ in 0..3 {
            let current = axis;
            axis = if axis == 2 { 0 } else { axis + 1 };
            let chain = &self.chains[current];
            if chain.through.get() == END {
                if !chain.dirty.replace(false) {
                    continue;
                }
                chain.through.set(chain.back.get());
            }
            self.next.set(axis);
            let first = chain.front.get();
            if first == chain.through.get() {
                chain.through.set(END);
            }
            let (_, lane, target) = unsafe { header.balance(links::Index::new_raw(first)) };
            let next = lane.links[current].replace(END);
            chain.front.set(next);
            if next == END {
                chain.back.set(END);
                chain.dirty.set(false);
            }
            let Wait::Credit(_, amount) = lane.waiting.get()? else {
                return None;
            };
            if lane.arm(header, self, first, amount, None).is_pending() {
                return None;
            }
            lane.clear();
            return Some(target);
        }
        None
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    Arithmetic {
        axis: fair::Axis<3>,
        current: usize,
        added: usize,
    },
    Limit {
        axis: fair::Axis<3>,
        current: usize,
        added: usize,
        limit: usize,
    },
    Backpressure {
        axis: fair::Axis<3>,
        required: usize,
        available: usize,
    },
    Credit(fair::Cause<usize, 3>),
}

struct Domain<T> {
    count: mem::raw::Count,
    saved: Cell<T>,
}

const _: [(); size_of::<Domain<()>>()] = [(); size_of::<u32>()];
const _: [(); size_of::<Domain<Option<NonZero<usize>>>>()] = [(); 2 * size_of::<usize>()];

// SAFETY: each domain embeds and exclusively transitions its own count.
unsafe impl<T> mem::raw::Edge for Domain<T> {
    fn count(&self) -> &mem::raw::Count {
        &self.count
    }
}

impl<T> Domain<T> {
    const fn new(saved: T) -> Self {
        Self {
            count: mem::raw::Count::empty(),
            saved: Cell::new(saved),
        }
    }

    fn hold<const FIRST: bool>(&self) -> Result<(), rc::Error> {
        if FIRST || mem::raw::Edge::is_empty(self) {
            unsafe { mem::raw::Edge::activate(self) };
            Ok(())
        } else {
            unsafe { mem::raw::Edge::try_retain(self) }
        }
    }

    fn release(&self) -> rc::Release {
        unsafe { mem::raw::Edge::release(self) }
    }
}

impl Domain<Option<NonZero<usize>>> {
    fn add<const FIRST: bool>(&self, amount: NonZero<usize>) {
        let previous = if FIRST { None } else { self.saved.get() };
        let total = previous.map_or(0, NonZero::get).wrapping_add(amount.get());
        self.saved.set(NonZero::new(total));
    }
}

fn subtract<A: mem::raw::Amount<3, usize>>(queued: &mut [usize; 3], amount: A) {
    let take = amount.get();
    for axis in A::AXES {
        queued[axis] = queued[axis].wrapping_sub(take[axis]);
    }
}

impl Payloads {
    fn charge<A: mem::raw::Amount<3, usize>>(
        &self,
        account: &Account,
        held: &mut [usize; 3],
        amount: A,
        wait: bool,
    ) -> Result<(), Refusal> {
        let add = amount.get();
        let mut next = [held[0].wrapping_add(add[0]), 0, 0];
        for index in [2, 1] {
            let current = held[index];
            let added = add[index];
            next[index] = current.checked_add(added).ok_or(Refusal::Arithmetic {
                axis: fair::Axis::ALL[index],
                current,
                added,
            })?;
        }
        let mut blocked = None;
        for index in [0, 2, 1] {
            let limit = self.limit[index];
            let current = held[index];
            let added = add[index];
            let fits = if index == 0 {
                added <= limit - current
            } else {
                next[index] <= limit
            };
            if fits {
                continue;
            }
            let axis = fair::Axis::ALL[index];
            if !wait || added > limit {
                return Err(Refusal::Limit {
                    axis,
                    current,
                    added,
                    limit,
                });
            }
            blocked.get_or_insert(Refusal::Backpressure {
                axis,
                required: added,
                available: limit - current,
            });
        }
        blocked.map_or(Ok(()), Err)?;
        self.debit(account, amount).map_err(Refusal::Credit)?;
        *held = next;
        Ok(())
    }

    fn debit<A: mem::raw::Amount<3, usize>>(
        &self,
        lane: &Account,
        amount: A,
    ) -> Result<(), fair::Cause<usize, 3>> {
        amount.try_acquire::<true>(&lane.held, &self.shared, &self.reserve)
    }

    fn refund<A: mem::raw::Amount<3, usize>>(&self, lane: &Account, amount: A) {
        // SAFETY: only a consuming transition of an original lane charge calls here.
        unsafe { amount.release(&lane.held, &self.shared, &self.reserve) };
        let units = amount.get();
        for axis in A::AXES {
            let chain = &self.chains[axis];
            if units[axis] != 0 && chain.front.get() != END {
                chain.dirty.set(true);
            }
        }
    }
}
