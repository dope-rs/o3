use std::borrow::BorrowMut;

use crate::buffer::{self, storage};

pub trait Sealed:
    Sized + BorrowMut<storage::Shared<Self::Backing>> + From<storage::Shared<Self::Backing>>
{
    type Backing: buffer::raw::Retain;
}

impl<O: buffer::raw::Retain> Sealed for storage::Shared<O> {
    type Backing = O;
}
