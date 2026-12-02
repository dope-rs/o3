use crate::depot::{arena::slab::key, capacity};

/// The rejected handle and exact slot observation from its first lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<Tag = (), const MAX: u32 = { u32::MAX }, C = capacity::Count> {
    Index {
        key: key::Handle<Tag, MAX, true>,
        capacity: C,
    },
    Uninitialized {
        key: key::Handle<Tag, MAX, true>,
        initialized: u32,
    },
    Free {
        key: key::Handle<Tag, MAX, true>,
        actual: key::Generation<MAX>,
    },
    Retired {
        key: key::Handle<Tag, MAX, true>,
        actual: key::Generation<MAX>,
    },
    Generation {
        key: key::Handle<Tag, MAX, true>,
        actual: key::Generation<MAX>,
    },
}
