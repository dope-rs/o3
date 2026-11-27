mod error;
pub mod total;

pub use error::Error;

/// Two observed values whose sum is outside their exact domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Overflow<T = usize> {
    pub current: T,
    pub added: T,
}
