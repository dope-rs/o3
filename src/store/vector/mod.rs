mod sealed;

pub(crate) use sealed::round::{Round, Trail};
pub use sealed::{
    inlines::{Bitwise, Borne, Top, Vacancy, Winding},
    pile::Pile,
};
