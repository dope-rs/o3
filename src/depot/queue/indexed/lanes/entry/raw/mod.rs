use std::{cell::UnsafeCell, mem, num::NonZero, ops::ControlFlow, task::Poll};

use crate::{
    alloc,
    base::{
        marker::ThreadBound,
        num::{Epoch, bounded},
    },
    depot::{
        self,
        array::Index,
        map::{
            self,
            keyed::exact::{self, Refusal, phase},
        },
        queue::indexed::lanes::{self, sealed::tables},
    },
    mem::{Lease, Rejected, Return, lease::Open},
};

mod slot;

pub use slot::Slot;

type Seat<'a, K, V, const N: usize, P> = exact::Slot<'a, K, lanes::Node<V, N>, tables::Heads<N>, P>;

pub trait Phase: Sized {
    fn vacate<'a, K: exact::Index + 'a, V: 'a, const N: usize>(
        seat: Seat<'a, K, V, N, Self>,
    ) -> Seat<'a, K, V, N, phase::Vacant>;

    /// # Safety
    /// The payload of this seat is initialised.
    unsafe fn publish<'a, K: exact::Index + 'a, V: 'a, const N: usize>(
        seat: Seat<'a, K, V, N, Self>,
    ) -> Seat<'a, K, V, N, phase::Occupied>;
}

const READY: Index<3> = Index::at::<0>();
const CANCEL: Index<3> = Index::at::<1>();
const LATER: Index<3> = Index::at::<2>();

enum State<B, W, R> {
    Queued(B, Option<W>),
    InFlight(W),
    Settled(R),
    Abandoned,
}

impl<B, W, R> State<B, W, R> {
    fn queued(self) -> (B, Option<W>) {
        match self {
            Self::Queued(value, waiter) => (value, waiter),
            _ => unreachable!("queued"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp<const MAX: u32>(pub bounded::raw::U32<0, MAX>, pub Epoch);

unsafe impl<const MAX: u32> depot::raw::Address for Stamp<MAX> {
    fn index(self) -> usize {
        self.0.into_usize()
    }
}

impl<const MAX: u32> exact::Index for Stamp<MAX> {
    fn index(self) -> usize {
        depot::raw::Address::index(self)
    }

    fn word(self) -> NonZero<u64> {
        self.1.get()
    }

    fn key(stored: exact::Stored<Self>) -> Self {
        Self(
            unsafe { bounded::raw::U32::from_proven(stored.index() as u32) },
            Epoch::new(stored.get(), ThreadBound::NEW),
        )
    }
}

type Rows<B, W, R, const MAX: u32> = lanes::Table<Stamp<MAX>, State<B, W, R>, 3>;
type Row<'a, B, W, R, const MAX: u32> = Slot<'a, Stamp<MAX>, State<B, W, R>, 3, phase::Occupied>;

pub struct Registry<B, W: Copy, R: Copy, const MAX: u32>(UnsafeCell<Rows<B, W, R, MAX>>);

struct Held<'a, B, W: Copy, R: Copy, const MAX: u32> {
    owner: &'a Registry<B, W, R, MAX>,
    key: Stamp<MAX>,
}

#[must_use]
pub struct Offer<'a, B, W: Copy, R: Copy, const MAX: u32>(Lease<Held<'a, B, W, R, MAX>, Open>);

impl<B, W: Copy, R: Copy, const MAX: u32> Registry<B, W, R, MAX> {
    pub fn try_new(plan: map::Plan) -> Result<Self, alloc::Error> {
        Ok(Self(UnsafeCell::new(lanes::Table::try_new(plan)?)))
    }

    fn occupied(&self, key: Stamp<MAX>) -> Option<Row<'_, B, W, R, MAX>> {
        unsafe { &mut *self.0.get() }.occupied(key)
    }

    fn front(&self, lane: Index<3>) -> Option<Row<'_, B, W, R, MAX>> {
        unsafe { &mut *self.0.get() }.front(lane)
    }

    pub fn enqueue(
        &self,
        key: Stamp<MAX>,
        value: B,
        waiter: W,
    ) -> Result<(), Rejected<B, Refusal<Stamp<MAX>>>> {
        let rows = unsafe { &mut *self.0.get() };
        let slot = match rows.try_vacant(key) {
            Ok(slot) => slot,
            Err(cause) => return Err(Rejected::new(value, cause)),
        };
        slot.insert(State::Queued(value, Some(waiter)))
            .move_to_back(READY);
        Ok(())
    }

    pub fn poll(&self, key: Stamp<MAX>, waiter: W) -> Option<Poll<R>> {
        let mut row = self.occupied(key)?;
        let result = match row.get_mut() {
            State::Queued(_, Some(wake)) | State::InFlight(wake) => {
                *wake = waiter;
                return Some(Poll::Pending);
            }
            State::Settled(result) => *result,
            State::Queued(_, None) | State::Abandoned => return None,
        };
        row.retire();
        Some(Poll::Ready(result))
    }

    pub fn abandon(&self, key: Stamp<MAX>) -> Option<B> {
        let mut row = self.occupied(key)?;
        let idle = row.lane().is_none();
        match row.get_mut() {
            State::Queued(_, waiter) if idle => *waiter = None,
            State::Queued(..) => return Some(row.remove().queued().0),
            State::Settled(_) => row.retire(),
            state @ State::InFlight(_) => {
                *state = State::Abandoned;
                row.move_to_back(CANCEL);
            }
            State::Abandoned => {}
        }
        None
    }

    pub fn pending(&self) -> (bool, bool, bool) {
        let rows = unsafe { &*self.0.get() };
        (
            !rows.is_vacant(READY),
            !rows.is_vacant(LATER),
            !rows.is_vacant(CANCEL),
        )
    }

    pub fn retry(&self) -> ControlFlow<()> {
        let Some(mut row) = self.front(LATER) else {
            return ControlFlow::Break(());
        };
        row.move_to_back(READY);
        ControlFlow::Continue(())
    }

    pub fn complete(&self, key: Stamp<MAX>, result: R) -> Option<W> {
        let mut row = self.occupied(key)?;
        let state = row.get_mut();
        match state {
            State::InFlight(waiter) => {
                let waiter = *waiter;
                *state = State::Settled(result);
                Some(waiter)
            }
            State::Abandoned => {
                row.retire();
                None
            }
            State::Queued(..) | State::Settled(_) => None,
        }
    }

    fn pop(&self, lane: Index<3>) -> Option<Row<'_, B, W, R, MAX>> {
        let mut row = self.front(lane)?;
        row.idle();
        Some(row)
    }

    pub fn cancel(&self) -> Option<Stamp<MAX>> {
        Some(self.pop(CANCEL)?.key())
    }

    pub fn settle(&self, key: Stamp<MAX>, error: Option<R>) {
        if let Some(mut row) = self.occupied(key)
            && let state @ State::Abandoned = row.get_mut()
        {
            match error {
                Some(cause) => *state = State::Settled(cause),
                None => row.retire(),
            }
        }
    }

    pub fn reject(&self, result: R) -> Option<(B, W)> {
        let mut row = match self.pop(READY) {
            Some(row) => row,
            None => self.pop(LATER)?,
        };
        let (value, Some(waiter)) = mem::replace(row.get_mut(), State::Settled(result)).queued()
        else {
            unreachable!("queued")
        };
        Some((value, waiter))
    }

    pub fn offer(&self) -> Option<Offer<'_, B, W, R, MAX>> {
        let key = self.pop(READY)?.key();
        Some(Offer(Lease::open(Held { owner: self, key }, ())))
    }
}

impl<'a, B, W: Copy, R: Copy, const MAX: u32> Held<'a, B, W, R, MAX> {
    fn row(self) -> Row<'a, B, W, R, MAX> {
        let live = unsafe {
            depot::raw::Proof::initialized((
                &mut (*self.owner.0.get()).values,
                self.key.0.into_usize(),
                self.key,
            ))
        };
        Slot {
            seat: exact::Table::resume(live),
        }
    }
}

impl<B, W: Copy, R: Copy, const MAX: u32> Return for Held<'_, B, W, R, MAX> {
    type Item = ();

    fn return_item(self, (): ()) {
        let mut row = self.row();
        match row.get() {
            State::Queued(_, Some(_)) => row.move_to_back(LATER),
            State::Queued(_, None) => drop(row.remove()),
            _ => unreachable!("queued"),
        }
    }
}

impl<B, W: Copy, R: Copy, const MAX: u32> Offer<'_, B, W, R, MAX> {
    pub fn key(&self) -> Stamp<MAX> {
        self.0.sink().key
    }

    pub fn submit(self) -> B {
        let mut row = self.0.into_parts().0.row();
        let state = row.get_mut();
        let (value, waiter) = mem::replace(state, State::Abandoned).queued();
        match waiter {
            Some(waiter) => *state = State::InFlight(waiter),
            None => row.move_to_back(CANCEL),
        }
        value
    }

    pub fn reject(self, result: R) -> (B, Option<W>) {
        let mut row = self.0.into_parts().0.row();
        let (value, waiter) = mem::replace(row.get_mut(), State::Settled(result)).queued();
        if waiter.is_none() {
            row.retire();
        }
        (value, waiter)
    }
}
