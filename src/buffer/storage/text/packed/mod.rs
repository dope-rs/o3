mod sealed;

pub use sealed::{
    inline::Inline,
    record::{Capsule, Record},
    sparse::{Records, Scan, ShortError, Sparse},
};
