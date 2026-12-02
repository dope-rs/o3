use std::{
    mem::{align_of, size_of},
    num, ops, pin,
};

use crate::{
    base::cell::{brand, region},
    buffer::storage::provided,
};

/// Runs with a fixed arena and retains its final reclamation authority.
pub trait Operation<S, T, C> {
    type Output;
    type Terminal;
    type Proof: Release<Self::Terminal, T>;

    fn run<'d>(
        self,
        token: region::Token<brand::Identity<'d>>,
        regions: (
            region::Token<region::Identity<'d>>,
            region::Token<region::Identity<'d, 1>>,
        ),
        root: provided::raw::Root<'d, T, C, ()>,
        state: pin::Pin<&'d mut S>,
        terminal: Loan<'d, Self::Terminal>,
    ) -> (Self::Output, End<'d, Self::Terminal, Self::Proof>)
    where
        Self: 'd;
}

/// Exact completed operation proof authorizing each remaining item's release.
pub trait Release<T, U> {
    fn release(&self, terminal: &mut T, item: U);
}

/// All slots are occupied or awaiting return to this arena's free list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Full {
    pub capacity: num::NonZero<u32>,
}

/// The sole terminal owner loan for this arena generation.
#[repr(transparent)]
pub struct Loan<'d, T> {
    pub(super) target: &'d mut T,
    pub(super) brand: region::Identity<'d>,
}

impl<'d, T> Loan<'d, T> {
    pub fn finish<P>(self, proof: P) -> End<'d, T, P> {
        End { loan: self, proof }
    }
}

impl<T> ops::Deref for Loan<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.target
    }
}

impl<T> ops::DerefMut for Loan<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.target
    }
}

const _: () = {
    assert!(size_of::<Loan<'_, ()>>() == size_of::<usize>());
    assert!(size_of::<Option<Loan<'_, ()>>>() == size_of::<usize>());
    assert!(align_of::<Loan<'_, ()>>() == align_of::<usize>());
};

/// Completed terminal authority retaining its original loan and exact proof.
pub struct End<'d, T, P> {
    loan: Loan<'d, T>,
    proof: P,
}

impl<T, P> End<'_, T, P> {
    pub(super) fn release<U>(&mut self, item: U)
    where
        P: Release<T, U>,
    {
        self.proof.release(&mut self.loan, item);
    }
}

const _: () = {
    assert!(size_of::<End<'_, (), ()>>() == size_of::<usize>());
    assert!(size_of::<Option<End<'_, (), ()>>>() == size_of::<usize>());
    assert!(align_of::<End<'_, (), ()>>() == align_of::<usize>());
};
