use std::convert::Infallible;

pub trait Grant: Sized {
    fn from_lane(lane: usize) -> Option<Self>;
}

impl Grant for Infallible {
    fn from_lane(_: usize) -> Option<Self> {
        None
    }
}

impl Grant for usize {
    fn from_lane(lane: usize) -> Option<Self> {
        Some(lane)
    }
}
