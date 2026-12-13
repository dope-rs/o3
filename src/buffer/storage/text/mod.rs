pub mod cut;
pub mod nested;
pub mod packed;
mod sealed;
pub mod tagged;

pub use sealed::{
    ascii::{Ascii, Byte},
    fields::{Fields, Fold},
    join::{Join, JoinError},
    nul::{InlineNul, Prefixes},
    parts::{Clean, Parts, Suffix, Terminated},
    prefix::Prefix,
    split::{Split, SplitError},
};
