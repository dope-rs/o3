use crate::buffer::{
    pool,
    write::{
        self,
        measured::{Plan, Source},
    },
};

pub struct Bound<'p, I> {
    pub(super) grant: pool::Limit<&'p pool::Pool, ()>,
    pub(super) source: I,
}

impl<I: Source> Bound<'_, I> {
    pub fn acquire(self) -> Option<pool::Span> {
        let grant = self.grant.acquire()?;
        let plan = Plan {
            source: self.source,
            len: grant.remaining(),
        };
        Some(unsafe { write::raw::Cursor::initialize(grant, plan) }.0)
    }
}
