use crate::depot::{arena::linked, queue::indexed::fifo};

pub trait Source<'s, H, D, P> {
    fn chain(&self) -> &fifo::raw::Chain<'s, H, D, P>;
}

impl<'s, H, D, P> Source<'s, H, D, P> for fifo::raw::Chain<'s, H, D, P> {
    fn chain(&self) -> &Self {
        self
    }
}

impl<'s, H, D, P, T, K, G> Source<'s, H, D, P>
    for linked::raw::Placed<'_, T, (fifo::raw::Chain<'s, H, D, P>, K), G>
{
    fn chain(&self) -> &fifo::raw::Chain<'s, H, D, P> {
        &self.get().0
    }
}
