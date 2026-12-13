pub use plan::Plan;

use crate::depot::queue::indexed::fifo::Plane;

pub mod keyed;
pub mod ledger;
mod plan;

pub enum Entry<O, V> {
    Occupied(O),
    Vacant(V),
}

impl<'a, P, const N: usize, const Q: usize>
    Entry<Plane<'a, (), P, N, Q, true>, Plane<'a, (), P, N, Q, false>>
{
    pub fn unlink(self) -> Plane<'a, (), P, N, Q, false> {
        match self {
            Self::Occupied(linked) => linked.unlink(),
            Self::Vacant(vacant) => vacant,
        }
    }
}
