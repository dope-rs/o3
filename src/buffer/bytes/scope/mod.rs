//! Selections tied to their original storage owner.

use std::convert::Infallible;

pub use range::Range;
pub use sealed::{
    owner::Owner,
    segments::{Count, Iter, Publish, Reserve, Segment, Segments},
    select::{Fixed, Selection},
    window::{Draft, Filled, Output, Window},
};
pub use view::View;

mod range;
mod sealed;
mod view;

/// Selects a byte range while preserving its source's ownership proof.
pub trait Source: Copy {
    type Selection;

    fn select(self, bytes: &[u8]) -> Option<Self::Selection>;
}

impl Source for () {
    type Selection = Infallible;

    fn select(self, _: &[u8]) -> Option<Self::Selection> {
        None
    }
}
