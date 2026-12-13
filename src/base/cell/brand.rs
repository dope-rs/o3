use std::marker;

use crate::base::cell::{Pair, region};

/// The invariant identity of one generative application domain.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Identity<'id>(marker::PhantomData<*mut &'id ()>);

impl region::Sealed for Identity<'_> {}

impl<'id> Identity<'id> {
    pub const fn claim<N>(seed: region::Seed<'id, (), N>) -> (region::Token<Self>, Pair<'id>) {
        (region::Token::new(), (seed.token(), region::Token::new()))
    }
}
