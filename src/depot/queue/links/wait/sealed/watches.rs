use crate::{depot, mem::slot};
use std::{cell::Cell, marker::PhantomData, pin::Pin, ptr::NonNull, task::Poll};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lane {
    First,
    Second,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refused {
    Occupied,
    Inactive,
}

#[derive(Clone, Copy)]
enum Status<P> {
    Idle,
    Waiting(Lane),
    Watching(P),
    Settling(P),
    Ready(bool),
}

type Row<A, W> = depot::raw::Entry<Body<A, W>>;
type List<A, W> = depot::raw::Links<Body<A, W>>;

struct Body<A, W: Copy> {
    owner: NonNull<Inbox<A, W>>,
    status: Cell<Status<NonNull<Publisher<A, W>>>>,
    alarm: Cell<Option<A>>,
}

pub struct Inbox<A, W: Copy> {
    parked: [List<A, W>; 2],
    ready: List<A, W>,
    wake: Cell<Option<W>>,
}

impl<A, W: Copy> Default for Inbox<A, W> {
    fn default() -> Self {
        Self {
            parked: [const { List::new() }; 2],
            ready: List::new(),
            wake: Cell::new(None),
        }
    }
}

impl<A, W: Copy> Inbox<A, W> {
    pub fn arm(&self, wake: W) {
        self.wake.set(Some(wake));
    }
}

#[repr(transparent)]
pub struct Publisher<A, W: Copy>(Cell<Option<NonNull<Row<A, W>>>>);

impl<A, W: Copy> Default for Publisher<A, W> {
    fn default() -> Self {
        Self(Cell::new(None))
    }
}

impl<A, W: Copy> Publisher<A, W> {
    pub fn publish(&self, check: impl FnOnce(&A) -> Poll<()>) -> Option<W> {
        let current = unsafe { self.0.get()?.as_ref() }.value();
        let alarm = current.alarm.take()?;
        current.status.set(Status::Settling(NonNull::from(self)));
        let late = check(&alarm).is_ready();
        let row = unsafe { self.0.get()?.as_ref() };
        let body = row.value();
        if !matches!(body.status.get(), Status::Settling(_)) {
            return None;
        }
        self.0.set(None);
        body.alarm.set(Some(alarm));
        body.status.set(Status::Ready(late));
        let inbox = unsafe { body.owner.as_ref() };
        unsafe { inbox.ready.push_back(Pin::new_unchecked(row)) };
        inbox.wake.take()
    }
}

#[repr(transparent)]
pub struct Watch<'q, A, W: Copy> {
    row: Row<A, W>,
    source: PhantomData<Cell<&'q Publisher<A, W>>>,
}

impl<'q, A, W: Copy> Watch<'q, A, W> {
    pub fn alarm<R>(&self, poll: impl FnOnce(&A) -> R) -> Option<R> {
        let cell = &self.row.value().alarm;
        let alarm = cell.take()?;
        let result = poll(&alarm);
        cell.set(Some(alarm));
        Some(result)
    }

    pub fn park(self: Pin<&Self>, lane: Lane) {
        self.unwatch();
        let body = self.row.value();
        let inbox = unsafe { body.owner.as_ref() };
        body.status.set(Status::Waiting(lane));
        unsafe { inbox.parked[lane as usize].push_back(Pin::new_unchecked(&self.row)) };
    }

    pub fn try_watch(self: Pin<&Self>, source: &'q Publisher<A, W>) -> Result<(), Refused> {
        let body = self.row.value();
        if source.0.get().is_some() {
            return Err(Refused::Occupied);
        }
        if unsafe { &*body.alarm.as_ptr() }.is_none() {
            return Err(Refused::Inactive);
        }
        self.unwatch();
        body.status.set(Status::Watching(NonNull::from(source)));
        source.0.set(Some(NonNull::from(&self.row)));
        Ok(())
    }

    pub fn unwatch(self: Pin<&Self>) {
        let body = self.row.value();
        let inbox = unsafe { body.owner.as_ref() };
        let queue = match body.status.replace(Status::Idle) {
            Status::Idle => return,
            Status::Watching(source) | Status::Settling(source) => {
                unsafe { source.as_ref() }.0.set(None);
                return;
            }
            Status::Waiting(lane) => &inbox.parked[lane as usize],
            Status::Ready(_) => &inbox.ready,
        };
        unsafe { queue.remove::<false>(Pin::new_unchecked(&self.row)) };
    }

    pub fn finish(self: Pin<&Self>) {
        self.unwatch();
        drop(self.row.value().alarm.take());
    }
}

impl<A, W: Copy> Drop for Watch<'_, A, W> {
    fn drop(&mut self) {
        unsafe { Pin::new_unchecked(&*self) }.unwatch();
    }
}

type Running<'a, 'q, F, T, A, W> = slot::Running<'a, F, T, Watch<'q, A, W>>;
type Start<'a, 'q, F, T, A, W> = Result<Running<'a, 'q, F, T, A, W>, (F, Option<A>)>;

impl<'q, F, T, A, W: Copy, const N: usize> slot::Batch<F, T, Watch<'q, A, W>, N, Inbox<A, W>> {
    pub fn try_start(self: Pin<&mut Self>, job: F, alarm: Option<A>) -> Start<'_, 'q, F, T, A, W> {
        let body = Body {
            owner: NonNull::from(self.as_ref().context().get_ref()),
            status: Cell::new(Status::Idle),
            alarm: Cell::new(alarm),
        };
        let watch = Watch {
            row: Row::new(body),
            source: PhantomData,
        };
        self.try_submit(job, watch)
            .map_err(|(job, watch)| (job, watch.row.value().alarm.take()))
    }

    pub fn waiting(self: Pin<&mut Self>, lane: Lane) -> Option<Running<'_, 'q, F, T, A, W>> {
        let first = self.as_ref().context().get_ref().parked[lane as usize].front()?;
        let ptr = NonNull::from(first.get_ref()).cast();
        self.select(ptr)
    }

    pub fn published(self: Pin<&mut Self>) -> Option<(Running<'_, 'q, F, T, A, W>, bool)> {
        let row = self.as_ref().context().get_ref().ready.pop_front()?;
        let Status::Ready(late) = row.value().status.replace(Status::Idle) else {
            unreachable!("ready")
        };
        let ptr = NonNull::from(row.get_ref()).cast();
        Some((self.select(ptr)?, late))
    }
}
