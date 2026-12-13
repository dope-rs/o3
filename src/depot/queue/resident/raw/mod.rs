//! Unsafe boundary for borrowed resident nodes and their stable hooks.

use std::convert::Infallible;

use crate::depot::{
    self,
    queue::{
        At, links,
        resident::{Lane, Lanes},
        round,
    },
};

mod entry;
mod view;

pub use entry::Entry;
pub(super) use view::Binding;
pub use view::View;

type Selected<'a, W, L, G = Infallible, P = Infallible> = At<'a, Lanes<W, L, G, P>, Lane>;
type Joined<'a, W, G> =
    round::Join<'a, [depot::raw::Node<Entry<W, G>>], [depot::raw::Node<links::raw::Chain>]>;
