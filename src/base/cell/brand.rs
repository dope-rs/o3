use std::{marker, pin};

use crate::base::cell::{Pair, pair, region};

/// The invariant identity of one generative application domain.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Identity<'id>(marker::PhantomData<*mut &'id ()>);

impl region::Sealed for Identity<'_> {}

impl<'id> Identity<'id> {
    pub const fn claim<N>(_: region::Seed<'id, (), N>) -> (region::Token<Self>, Pair<'id>) {
        (region::Token::new(), pair())
    }
}

impl Identity<'_> {
    /// Lends the pinned root and its exclusive application and region permissions.
    pub fn scope_pinned<T: ?Sized, R>(
        mut root: pin::Pin<&mut T>,
        f: impl for<'id> FnOnce(region::Token<Identity<'id>>, Pair<'id>, pin::Pin<&'id mut T>) -> R,
    ) -> R {
        region::Seed::scope(&mut root, |seed, root| {
            let (token, pair) = Identity::claim(seed);
            f(token, pair, root.as_mut())
        })
    }
}
