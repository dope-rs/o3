use crate::data::bytes::write;

pub trait Tells<const N: usize> {
    const TEXT: write::Fixed<N>;
}
