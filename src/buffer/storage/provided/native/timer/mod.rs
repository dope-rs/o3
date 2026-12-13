use std::time::{Duration, Instant};

use crate::base::time;

mod sealed;
pub(super) use sealed::Sealed;
pub use sealed::{clock::Clock, ticket::Ticket};

pub trait Start: Sealed {
    fn due(self, now: Instant) -> Option<Instant>;
}

impl Start for () {
    fn due(self, _: Instant) -> Option<Instant> {
        None
    }
}

impl Start for Instant {
    fn due(self, _: Instant) -> Option<Instant> {
        Some(self)
    }
}

impl Start for Duration {
    fn due(self, now: Instant) -> Option<Instant> {
        Some(time::saturating_add(now, self))
    }
}
