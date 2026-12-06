//! Generation-checked FIFO topology over caller-owned keyed slots.

use std::marker::PhantomData;

mod link;
mod sealed;

pub use link::Link;
pub use sealed::{fifo::Fifo, slot::Slot};

type Domain<K, P> = PhantomData<fn(K, P) -> (K, P)>;

/// The retained owner holds its selected-slot authority, exact key/link pair, FIFO and plane.
/// The link is initialized; LINKED means FIFO membership, otherwise canonical vacancy.
/// The phase holds until its authorized transition; borrowed outputs retain their prescribed root authority.
pub struct Membership<const LINKED: bool>;

impl<const LINKED: bool> crate::depot::raw::Sealed for Membership<LINKED> {}

/// A mutable owner projection preserves the retained slot's exact identity, root,
/// key, link, FIFO, plane and membership throughout every resulting borrow.
pub struct Exclusive;

impl crate::depot::raw::Sealed for Exclusive {}
