use crate::buffer::{hold, resident::staging::Buf};

pub trait Sealed {}

impl<P> Sealed for hold::raw::Empty<'_, P> {}
impl<P> Sealed for Buf<'_, P> {}
