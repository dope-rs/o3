pub trait Sealed {
    fn cast(index: usize) -> Self;
}

impl Sealed for usize {
    fn cast(index: usize) -> Self {
        index
    }
}

impl Sealed for u16 {
    fn cast(index: usize) -> Self {
        index as u16
    }
}

impl Sealed for u32 {
    fn cast(index: usize) -> Self {
        index as u32
    }
}
