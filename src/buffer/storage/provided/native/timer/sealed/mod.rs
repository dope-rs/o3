use std::time::{Duration, Instant};

pub(super) mod clock;
pub(super) mod ticket;

pub trait Sealed {}

impl Sealed for () {}
impl Sealed for Instant {}
impl Sealed for Duration {}
