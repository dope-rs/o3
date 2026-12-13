mod arena;
mod bytes;
pub mod common;
mod index;
mod lanes;
mod layout;
mod resident;
mod store;

use common::buffer::pool::Reentrant;

#[global_allocator]
static ALLOCATOR: Reentrant = Reentrant;
