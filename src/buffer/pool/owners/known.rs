use crate::buffer;

pub trait Known: buffer::raw::Transfer {
    fn len(&self) -> usize;
}

impl Known for [u8] {
    fn len(&self) -> usize {
        <[u8]>::len(self)
    }
}

impl<const N: usize, const WIDTH: usize> Known for [&[u8; WIDTH]; N] {
    fn len(&self) -> usize {
        const { N * WIDTH }
    }
}

impl<T: Known + ?Sized> Known for &T {
    fn len(&self) -> usize {
        T::len(self)
    }
}

impl<I: Known> Known for (&[u8], I) {
    fn len(&self) -> usize {
        self.0.len() + self.1.len()
    }
}
