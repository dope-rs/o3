use std::{marker, pin};

use crate::base::cell::{Pair, pair, region};

/// The invariant identity of one generative application domain.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Identity<'id>(marker::PhantomData<*mut &'id ()>);

impl region::Sealed for Identity<'_> {}

impl Identity<'_> {
    /// Lends the pinned root and its exclusive application and region permissions.
    pub fn scope_pinned<T: ?Sized, R>(
        root: pin::Pin<&mut T>,
        f: impl for<'id> FnOnce(region::Token<Identity<'id>>, Pair<'id>, pin::Pin<&'id mut T>) -> R,
    ) -> R {
        f(region::Token::new(), pair(), root)
    }
}
