//! Allocation-owner retention projected onto accounting authorities.

use std::num::NonZero;

pub use charge::Charge;
pub use error::Error;
pub(in crate::buffer) use owner::Backing;
pub use owner::Owner;
pub use sealed::copies::{CopyError, Retention};

use crate::buffer;

mod charge;
mod error;
pub mod evidence;
pub mod limits;
mod owner;
pub mod ranges;
pub mod raw;
mod sealed;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    min: usize,
    factor: usize,
}

impl Policy {
    pub const fn new(min: usize, factor: usize) -> Self {
        Self { min, factor }
    }

    pub fn can_share(
        self,
        logical: NonZero<usize>,
        resident: &(impl buffer::Residency + ?Sized),
    ) -> bool {
        match self.limit(logical) {
            Some(limit) => limit.get() == usize::MAX || resident.resident() <= limit.get(),
            None => false,
        }
    }

    fn limit(self, logical: NonZero<usize>) -> Option<NonZero<usize>> {
        if logical.get() < self.min {
            return None;
        }
        Some(logical.saturating_mul(NonZero::new(self.factor)?))
    }

    pub const fn try_limit(self, logical: usize) -> Result<limits::Bound, limits::Error> {
        if logical < self.min || self.factor == 0 {
            return Ok(limits::Bound::new(logical));
        }
        match logical.checked_mul(self.factor) {
            Some(resident) => Ok(limits::Bound::new(resident)),
            None => Err(limits::Error::Scale {
                logical,
                factor: self.factor,
            }),
        }
    }
}

const _: () = assert!(core::mem::size_of::<Policy>() == 2 * core::mem::size_of::<usize>());

/// Exact component and operands that overflowed while combining charges.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Overflow {
    Logical { left: usize, right: usize },
    Resident { left: usize, right: usize },
    Owners { left: usize, right: usize },
}

const _: () = assert!(core::mem::size_of::<Overflow>() == 3 * core::mem::size_of::<usize>());
