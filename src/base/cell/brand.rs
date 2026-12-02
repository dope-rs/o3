use std::{marker, pin};

use crate::base::cell::{Sealed, region};

/// The invariant identity of one generative application domain.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Identity<'id>(marker::PhantomData<*mut &'id ()>);

impl Sealed for Identity<'_> {}

impl Identity<'_> {
    /// Lends the pinned root and its exclusive application and region permissions.
    pub fn scope_pinned<T: ?Sized, R>(
        root: pin::Pin<&mut T>,
        f: impl for<'id> FnOnce(
            region::Token<Identity<'id>>,
            (
                region::Token<region::Identity<'id>>,
                region::Token<region::Identity<'id, 1>>,
            ),
            pin::Pin<&'id mut T>,
        ) -> R,
    ) -> R {
        f(
            region::Token::new(),
            (region::Token::new(), region::Token::new()),
            root,
        )
    }
}
