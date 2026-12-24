mod sealed;

pub(crate) use sealed::round::{Round, Trail};
pub use sealed::{
    inlines::{Borne, Copied, Dropped, Occupied, Vacant},
    pile::Pile,
};
