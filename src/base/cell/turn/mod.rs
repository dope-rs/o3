use std::{
    cell::Cell,
    future::Future,
    marker::{PhantomData, PhantomPinned},
    pin::Pin,
    ptr::NonNull,
    task::{Context, Poll, Waker},
};

use crate::base::marker::ThreadBound;

mod sealed;

pub(crate) use sealed::Sealed;
pub use sealed::access::Access;

pub trait Family {
    type Input<'turn>
    where
        Self: 'turn;
}

pub trait Step<C: Family> {
    type Output;

    fn run<'s, 'turn: 's>(self, input: &'s mut C::Input<'turn>, first: bool) -> Self::Output
    where
        C: 'turn;
}

type Slot = Cell<Option<NonNull<()>>>;

struct Frame<'call, 'turn: 'call, C: Family + 'turn> {
    input: &'call mut C::Input<'turn>,
    first: bool,
    loans: PhantomData<*mut (&'call (), &'turn (), C)>,
}

pub struct Publisher<'a, C: Family>(&'a Pair<C>);

struct Publication<'a>(&'a Slot);

impl Drop for Publication<'_> {
    fn drop(&mut self) {
        self.0.set(None);
    }
}

impl<C: Family> Publisher<'_, C> {
    pub fn poll<'turn, F: Future>(
        &mut self,
        input: &mut C::Input<'turn>,
        future: Pin<&mut F>,
    ) -> Poll<F::Output>
    where
        C: 'turn,
    {
        let mut frame = Frame::<C> {
            input,
            first: true,
            loans: PhantomData,
        };
        let slot = &self.0.slot;
        slot.set(Some(NonNull::from(&mut frame).cast()));
        let _active = Publication(slot);
        future.poll(&mut Context::from_waker(Waker::noop()))
    }
}

pub struct Pair<C: Family> {
    slot: Slot,
    family: PhantomData<*mut C>,
    _thread: ThreadBound,
    _pin: PhantomPinned,
}

impl<C: Family> Default for Pair<C> {
    fn default() -> Self {
        Self::new()
    }
}

impl<C: Family> Pair<C> {
    pub const fn new() -> Self {
        Self {
            slot: Cell::new(None),
            family: PhantomData,
            _thread: ThreadBound::NEW,
            _pin: PhantomPinned,
        }
    }

    pub fn split(&mut self) -> (Access<'_, C>, Publisher<'_, C>) {
        let driver = Publisher(self);
        let access = Access {
            slot: NonNull::from(&driver.0.slot),
            brand: PhantomData,
            _thread: ThreadBound::NEW,
        };
        (access, driver)
    }

    pub fn adapt<M, O>(make: M) -> impl Machine<C, Output = O>
    where
        M: for<'id> AsyncFnOnce(Access<'id, C>) -> O,
    {
        Owner::<C, _, _>::new(move |slot| async move {
            let mut id = ();
            make(Access::fresh(&mut id, slot)).await
        })
    }
}

pub trait Machine<C: Family>: Sealed {
    type Output;

    fn poll<'call, 'turn: 'call>(
        self: Pin<&'call mut Self>,
        input: &'call mut C::Input<'turn>,
    ) -> Poll<Self::Output>
    where
        C: 'turn;
}

enum Body<I, F> {
    Start(Option<I>),
    Running(F),
}

struct Owner<C: Family, I, F> {
    body: Body<I, F>,
    pair: Pair<C>,
}

impl<C: Family, I: FnOnce(NonNull<Slot>) -> F, F: Future> Owner<C, I, F> {
    fn new(init: I) -> Self {
        Self {
            body: Body::Start(Some(init)),
            pair: Pair::new(),
        }
    }
}

impl<C: Family, I: FnOnce(NonNull<Slot>) -> F, F: Future> Machine<C> for Owner<C, I, F> {
    type Output = F::Output;

    fn poll<'call, 'turn: 'call>(
        mut self: Pin<&'call mut Self>,
        input: &'call mut C::Input<'turn>,
    ) -> Poll<Self::Output>
    where
        C: 'turn,
    {
        let Some((future, mut driver)) = sealed::project(self.as_mut()) else {
            return Poll::Pending;
        };
        let result = driver.poll(input, future);
        if result.is_ready() {
            sealed::retire(self);
        }
        result
    }
}
