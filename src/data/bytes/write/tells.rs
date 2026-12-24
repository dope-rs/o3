use crate::data::bytes::write;

/// a type that stands for a constant text
pub trait Tells<const N: usize> {
    const TEXT: write::Fixed<N>;
}
