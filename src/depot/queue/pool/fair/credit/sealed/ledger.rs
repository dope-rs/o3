use crate::{
    alloc::{self, array},
    base::marker::ThreadBound,
    mem::{self, credit::fair},
};
use std::{array::from_fn, cell::Cell, num::NonZero, ops::ControlFlow};

type Index = NonZero<u32>;

pub(super) struct Ledger<S> {
    held: Cell<[u32; 2]>,
    pub(super) reserve: [u32; 2],
    pub(super) state: S,
}

impl<S> Ledger<S> {
    pub(super) fn demand(&self, amount: [u32; 2]) -> [u32; 2] {
        mem::raw::Amount::demand(amount, &self.held, &self.reserve)
    }

    pub(super) fn debit(&self, shared: &Cell<[u32; 2]>, amount: [u32; 2], demand: [u32; 2]) {
        let held = self.held.get();
        let spare = shared.get();
        self.held.set(from_fn(|i| held[i] + amount[i]));
        shared.set(from_fn(|i| spare[i] - demand[i]));
    }

    pub(super) fn release(&self, shared: &Cell<[u32; 2]>, amount: [u32; 2]) {
        unsafe { mem::raw::Amount::release(amount, &self.held, shared, &self.reserve) };
    }
}

#[derive(Clone, Copy)]
pub struct Position(pub(super) Index);

pub struct Accounts<S> {
    pub(super) lanes: array::raw::Block<Ledger<S>, Index>,
    pub(super) limit: [u32; 2],
    pub(super) shared: Cell<[u32; 2]>,
    _bound: ThreadBound,
}

impl<S> Accounts<S> {
    pub fn try_new(lanes: Index, shared: [u32; 2], reserved: [u32; 2]) -> Result<Self, alloc::Error>
    where
        S: Default,
    {
        for i in 0..2 {
            shared[i].checked_add(reserved[i]).ok_or(alloc::Overflow)?;
        }
        let base = reserved.map(|n| n / lanes);
        let extra = reserved.map(|n| n % lanes);
        let mut fill = array::raw::Fill::new(array::raw::Block::try_new(lanes, ())?);
        let lanes = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    let index = vacant.index() as u32;
                    vacant.insert(Ledger {
                        held: Cell::new([0; 2]),
                        reserve: from_fn(|i| base[i] + u32::from(index < extra[i])),
                        state: S::default(),
                    })
                }
                ControlFlow::Break(block) => break block,
            };
        };
        Ok(Self {
            lanes,
            limit: shared,
            shared: Cell::new(shared),
            _bound: ThreadBound::NEW,
        })
    }

    pub(in crate::depot) fn width(&self) -> usize {
        self.lanes.len()
    }

    pub(super) fn balance(&self, index: Position) -> &Ledger<S> {
        unsafe { self.lanes.get_unchecked(index.0.get() as usize - 1) }
    }

    pub(super) fn charge<const COMMIT: bool>(
        &self,
        index: Position,
        amount: [u32; 2],
    ) -> Result<(), fair::Cause<u32, 2>> {
        let lane = self.balance(index);
        mem::raw::Amount::try_acquire::<COMMIT>(amount, &lane.held, &self.shared, &lane.reserve)
    }
}
