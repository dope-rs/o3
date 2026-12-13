use crate::base::num;

pub trait Length: num::raw::Width {
    fn into_usize(self) -> usize {
        self.offset()
    }

    fn truncate(&mut self, len: usize) {
        if len < self.into_usize() {
            *self = Self::from_usize(len);
        }
    }
}

impl<W: num::raw::Width> Length for W {}
