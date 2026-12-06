use crate::depot::{arena::slab::key, capacity, queue::links};

/// The rejected handle and exact slot observation from its first lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<Tag = (), const MAX: u32 = { u32::MAX }, C = capacity::Count> {
    Index {
        key: key::Handle<Tag, MAX, links::Index>,
        capacity: C,
    },
    Uninitialized {
        key: key::Handle<Tag, MAX, links::Index>,
        initialized: u32,
    },
    Free {
        key: key::Handle<Tag, MAX, links::Index>,
        actual: key::Generation<MAX>,
    },
    Retired {
        key: key::Handle<Tag, MAX, links::Index>,
        actual: key::Generation<MAX>,
    },
    Generation {
        key: key::Handle<Tag, MAX, links::Index>,
        actual: key::Generation<MAX>,
    },
}
