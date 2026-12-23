use crate::proof::outcome;

mod base64;
mod front;
mod percent;
mod row;
mod sealed;
mod sorted;
mod walk;
pub use base64::Base64;
pub use front::Front;
pub use percent::Percent;
pub use sealed::{
    clean::{Affix, Clean, Fields, Split},
    joined::Joined,
};
pub use sorted::Sorted;
pub use walk::Walk;

#[derive(Debug, Eq, PartialEq)]
pub enum Size {
    Overflow(outcome::Overload<usize, usize>),
    Mismatch(outcome::Unequal<usize, usize>),
}
