use std::{cell::Cell, marker};

#[derive(Default)]
pub struct Pinned {
    pub value: Cell<usize>,
    pub pin: marker::PhantomPinned,
}
