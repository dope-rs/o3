use crate::{
    buffer::{
        pool,
        storage::{self, alloc},
        write::consume,
    },
    mem::{credit, rc},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocError {
    Capacity(consume::Error),
    Budget(credit::Error),
    Retain(rc::Error),
    Layout(pool::LayoutError),
    Exhausted(crate::alloc::Exhausted),
}

impl From<storage::AllocError<credit::Error>> for AllocError {
    fn from(error: storage::AllocError<credit::Error>) -> Self {
        match error {
            storage::AllocError::Capacity(error) => Self::Capacity(error),
            storage::AllocError::Exhausted(error) => Self::Exhausted(error),
            storage::AllocError::Budget(error) => Self::Budget(error),
        }
    }
}

impl From<alloc::Error<credit::Error>> for AllocError {
    fn from(error: alloc::Error<credit::Error>) -> Self {
        match error {
            alloc::Error::Budget(error) => Self::Budget(error),
            alloc::Error::Allocation(error) => Self::Exhausted(error),
        }
    }
}
