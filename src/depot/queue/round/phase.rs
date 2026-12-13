use std::marker::PhantomData;

use crate::depot;

/// Sole authority retains reciprocal resident/lane stores and the indexed FIFO.
/// Active membership exactly reflects nonemptiness; hooks and heads are disjoint.
/// Projections and destruction cannot mutate or reenter this topology.
#[derive(Debug)]
pub struct Ready<P>(PhantomData<fn(P) -> P>);

/// Ready holds and the supplied index or detached capability is exclusively vacant
/// in this exact resident store until the consuming insertion.
#[derive(Clone, Copy, Debug)]
pub struct Vacant;

/// Ready holds and the supplied resident index is a member of this exact FIFO
/// until the consuming removal; returned capabilities retain its original lifetime.
#[derive(Clone, Copy, Debug)]
pub struct Linked;

/// Ready holds; the supplied resident is this FIFO's current front. These
/// memberships remain unchanged until the consuming transition.
#[derive(Clone, Copy, Debug)]
pub struct Head;

impl depot::raw::Sealed for Ready<Vacant> {}
impl depot::raw::Sealed for Ready<Linked> {}
impl depot::raw::Sealed for Ready<Head> {}
