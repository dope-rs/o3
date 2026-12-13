use std::{marker::PhantomData, mem, ptr::NonNull};

use crate::{
    depot::arena::flight::sealed::{
        ATTACHED, BOUND, Brand, Drain, Entry, Group, Live, PENDING, RESERVED, Wire,
    },
    mem::{Lease, Return, lease, slot},
};

pub struct Port<'d, P, T: Copy, const I: u32, const G: u32, R, F>(Brand<'d, (P, R, F), T>);

pub struct Issuer<'q, 'd, P, T: Copy, const I: u32, const G: u32>(Brand<'d, (&'q (), P), T>);

pub struct Stopped<'q, 'd, P, T: Copy, const I: u32, const G: u32>(Brand<'d, (&'q mut (), P), T>);

impl<'d, P, T: Copy, const I: u32, const G: u32, R, F> Port<'d, P, T, I, G, R, F> {
    pub(super) const fn new() -> Self {
        Self(PhantomData)
    }

    pub fn issue(&self) -> Issuer<'_, 'd, P, T, I, G> {
        Issuer(PhantomData)
    }

    pub fn bind(
        &self,
        drain: &Drain<'d, P, T, I, G>,
        receipt: R,
    ) -> Option<Complete<'d, P, T, I, G>>
    where
        R: Into<Wire<T, I, G>>,
    {
        let wire = receipt.into();
        let live = drain.arena.bind(wire)?;
        Some(Complete(Lease::open(Claim(live), ())))
    }

    pub fn stop<'q>(
        &'q mut self,
        drain: &Drain<'d, P, T, I, G>,
        proof: F,
    ) -> Stopped<'q, 'd, P, T, I, G> {
        drop(proof);
        drain.arena.finish();
        Stopped(PhantomData)
    }
}

struct Claim<'d, P, T: Copy, const I: u32, const G: u32, const MASK: usize>(Live<'d, P, T, I, G>);

impl<P, T: Copy, const I: u32, const G: u32, const MASK: usize> Return
    for Claim<'_, P, T, I, G, MASK>
{
    type Item = ();

    fn return_item(self, (): ()) {
        self.0.release::<MASK>();
    }
}

#[must_use]
pub struct Reserved<'q, 'd, P, T: Copy, const I: u32, const G: u32>(
    Lease<Claim<'d, P, T, I, G, RESERVED>, lease::Open>,
    PhantomData<&'q ()>,
);

impl<'q, 'd, P, T: Copy, const I: u32, const G: u32> Reserved<'q, 'd, P, T, I, G> {
    pub(super) fn new(live: Live<'d, P, T, I, G>, _: &Issuer<'q, 'd, P, T, I, G>) -> Self {
        Self(Lease::open(Claim(live), ()), PhantomData)
    }

    pub fn wire(&self) -> Wire<T, I, G> {
        self.0.sink().0.wire()
    }

    pub fn commit(self) -> Ticket<'d, P, T, I, G> {
        let (Claim(live), ()) = self.0.into_parts();
        Ticket::new(live)
    }
}

#[must_use]
pub struct Ticket<'d, P, T: Copy, const I: u32, const G: u32, B = ()>(
    Lease<Claim<'d, P, T, I, G, ATTACHED>, lease::Open>,
    PhantomData<*mut B>,
);

impl<'d, P, T: Copy, const I: u32, const G: u32> Ticket<'d, P, T, I, G> {
    pub(super) fn attach<B: Copy + 'd>(
        self,
        filled: slot::Occupied<'_, B>,
    ) -> Ticket<'d, P, T, I, G, B> {
        mem::forget(filled);
        Ticket(self.0, PhantomData)
    }
}

impl<'d, P, T: Copy, const I: u32, const G: u32, B> Ticket<'d, P, T, I, G, B> {
    fn new(live: Live<'d, P, T, I, G>) -> Self {
        Self(Lease::open(Claim(live), ()), PhantomData)
    }

    pub(super) fn settle(
        self,
        group: NonNull<Group<T, I, G>>,
    ) -> Result<NonNull<Entry<T, I, G>>, Self> {
        let (Claim(live), ()) = self.0.into_parts();
        live.settle(group).map_err(Self::new)
    }

    pub fn wire(&self) -> Wire<T, I, G> {
        self.0.sink().0.wire()
    }

    pub fn value(&self) -> T {
        self.0.sink().0.value()
    }

    pub fn is_pending(&self) -> bool {
        self.0.sink().0.is_pending()
    }
}

#[must_use]
pub struct Complete<'d, P, T: Copy, const I: u32, const G: u32, const LAST: bool = false>(
    Lease<Claim<'d, P, T, I, G, BOUND>, lease::Open>,
);

impl<P, T: Copy, const I: u32, const G: u32, const LAST: bool> Complete<'_, P, T, I, G, LAST> {
    pub fn wire(&self) -> Wire<T, I, G> {
        self.0.sink().0.wire()
    }

    pub fn value(&self) -> T {
        self.0.sink().0.value()
    }
}

impl<'d, P, T: Copy, const I: u32, const G: u32> Complete<'d, P, T, I, G> {
    pub fn more(self) -> T {
        let value = self.value();
        drop(self);
        value
    }

    pub fn last(self) -> T {
        let (Claim(live), ()) = self.0.into_parts();
        let value = live.value();
        live.release::<{ PENDING | BOUND }>();
        value
    }

    pub fn terminal(self) -> Complete<'d, P, T, I, G, true> {
        self.0.sink().0.terminal();
        Complete(self.0)
    }
}

impl<'d, P, T: Copy, const I: u32, const G: u32> Complete<'d, P, T, I, G, true> {
    pub(super) fn live(&self) -> &Live<'d, P, T, I, G> {
        &self.0.sink().0
    }

    pub(super) fn into_live(self) -> Live<'d, P, T, I, G> {
        let (Claim(live), ()) = self.0.into_parts();
        live
    }
}

const _: () = {
    assert!(size_of::<Option<Ticket<'static, (), u64, 24, 32>>>() == size_of::<usize>());
    assert!(size_of::<Option<Reserved<'static, 'static, (), u64, 24, 32>>>() == size_of::<usize>());
    assert!(size_of::<Option<Complete<'static, (), u64, 24, 32>>>() == size_of::<usize>());
    assert!(size_of::<Option<Complete<'static, (), u64, 24, 32, true>>>() == size_of::<usize>());
    assert!(size_of::<Port<'static, (), u64, 24, 32, Wire<u64, 24, 32>, u64>>() == 0);
    assert!(size_of::<Issuer<'static, 'static, (), u64, 24, 32>>() == 0);
    assert!(size_of::<Stopped<'static, 'static, (), u64, 24, 32>>() == 0);
};
