use std::{cell::Cell, task::Poll, time::Instant};

use crate::{
    buffer::storage::provided::{
        self, native,
        native::timer::{Clock, Start},
    },
    depot::heap::leased::{self, State, sealed},
    mem::{self, lease, quota},
};

type Wake<W> = Cell<Option<W>>;
type Active<'d, C, W> = provided::raw::Root<'d, (), Clock<C, W>, native::raw::Ring>;
type Budget<'q, Tag> = mem::Lease<quota::Return<'q, Tag, usize>>;

struct ReturnRoot<'d, C, W: Copy>(Active<'d, C, W>);

pub struct Ticket<'d, C, W: Copy>(mem::Lease<ReturnRoot<'d, C, W>, lease::Open>);

const _: () = {
    assert!(size_of::<Active<'_, (), ()>>() == size_of::<usize>());
    assert!(size_of::<leased::Key>() == size_of::<u32>());
    assert!(size_of::<Ticket<'_, (), ()>>() == 2 * size_of::<usize>());
};

impl<C, W: Copy> mem::Return for ReturnRoot<'_, C, W> {
    type Item = leased::Key;

    fn return_item(self, item: Self::Item) {
        self.0.release(item);
    }
}

impl<'d, C, W: Copy> Active<'d, C, W> {
    pub fn reserve(self) -> Option<Ticket<'d, C, W>> {
        // SAFETY: this thread-bound command invokes no caller and retains no loan.
        let timers = unsafe { &mut *self.context().timers.get() };
        let slot = timers.reserve(Cell::new(None))?;
        Some(Ticket(mem::Lease::open(ReturnRoot(self), slot)))
    }

    fn release(self, key: leased::Key) -> Option<Instant> {
        // SAFETY: only the issuing lease returns this key, once. Neither the
        // priority nor the wake has a destructor that could reenter the clock.
        unsafe { sealed::remove(&mut *self.context().timers.get(), key).1 }
    }

    pub fn earliest(self) -> Option<Instant> {
        self.context().earliest()
    }

    unsafe fn due(&self, now: Instant) -> Option<leased::Minimum<'_, Instant, Wake<W>>> {
        let first = unsafe { &mut *self.context().timers.get() }.minimum()?;
        (*first.priority() <= now).then_some(first)
    }

    pub fn first_due<'q, Tag>(
        self,
        now: Instant,
        quota: &'q quota::Ledger<Tag>,
    ) -> Option<(W, Budget<'q, Tag>)> {
        // SAFETY: only Instant ordering and built-in quota operations run under
        // the exclusive loan. Activation happens after returning the copied wake.
        let first = unsafe { self.due(now) }?;
        let mut budget = quota.lease_up::<Tag>(usize::MAX);
        let wake = fire(first, budget.take()?);
        Some((wake, budget))
    }

    pub fn next_due(self, now: Instant, permit: quota::Take<'_>) -> Option<W> {
        // SAFETY: this new turn owns the only loan until the wake is taken.
        Some(fire(unsafe { self.due(now) }?, permit))
    }
}

fn fire<W: Copy>(first: leased::Minimum<'_, Instant, Wake<W>>, permit: quota::Take<'_>) -> W {
    permit.commit();
    let Some(wake) = first.fire().take() else {
        unreachable!("wake")
    };
    wake
}

impl<'d, C, W: Copy> Ticket<'d, C, W> {
    pub fn owner(&self) -> Active<'d, C, W> {
        self.0.sink().0
    }

    /// # Safety
    /// Hold no other timer loan and end the selection before any external call.
    unsafe fn select(&self) -> leased::Selected<'_, Instant, Wake<W>> {
        let timers = self.owner().context().timers.get();
        // SAFETY: the private lease retains its issuing root and live key together.
        unsafe { sealed::select(&mut *timers, self.0.item()) }
    }

    pub fn is_armed(&self) -> bool {
        // SAFETY: the entire command is a phase inspection.
        !matches!(unsafe { self.select() }.state(), State::Idle)
    }

    pub fn set<const REPLACE: bool>(&self, due: Instant, wake: W) {
        // SAFETY: the exclusive selection performs only Instant comparisons and
        // a Copy wake update, including when the existing deadline stays armed.
        unsafe { self.select() }.set::<REPLACE>(due).set(Some(wake));
    }

    pub fn clear(&self) -> State<Instant> {
        // SAFETY: no external code runs before the retained selection is spent.
        let selected = unsafe { self.select() };
        if matches!(selected.state(), State::Idle) {
            return State::Idle;
        }
        withdraw(selected)
    }

    pub fn poll<S: Start>(&self, now: Instant, wake: W, start: S) -> Poll<()> {
        // SAFETY: Start is closed to unit, Instant and Duration. Resolution,
        // heap repair and updating the Copy wake cannot invoke another command.
        let selected = unsafe { self.select() };
        let resident = match selected.state() {
            State::Idle => {
                let Some(at) = start.due(now) else {
                    return Poll::Pending;
                };
                if at <= now {
                    return Poll::Ready(());
                }
                selected.set::<false>(at)
            }
            State::Armed(at) if *at > now => selected.resident(),
            State::Armed(_) | State::Fired => {
                withdraw(selected);
                return Poll::Ready(());
            }
        };
        resident.set(Some(wake));
        Poll::Pending
    }

    pub fn remove(self) -> (Active<'d, C, W>, Option<Instant>) {
        let (ReturnRoot(root), slot) = self.0.into_parts();
        (root, root.release(slot))
    }
}

fn withdraw<W: Copy>(selected: leased::Selected<'_, Instant, Wake<W>>) -> State<Instant> {
    let (priority, wake) = selected.clear();
    match priority {
        Some(at) => {
            wake.set(None);
            State::Armed(at)
        }
        None => State::Fired,
    }
}
