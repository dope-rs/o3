use crate::{alloc, mem::rc};

#[derive(Debug)]
/// Failure while retaining a completely validated compact range set.
pub enum Error {
    Metadata(alloc::Error),
    Retain(rc::Error),
}

const _: () = assert!(size_of::<Error>() <= 2 * size_of::<usize>());
