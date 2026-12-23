use crate::proof::width;

pub trait Tallying: width::Bitwidth<Mass = Self, Naked = Self> + TryFrom<u32> {
    fn widen(self) -> u128;
    fn low(value: u128) -> Self;
}

impl Tallying for u8 {
    fn widen(self) -> u128 {
        self as u128
    }
    fn low(value: u128) -> Self {
        value as Self
    }
}
impl Tallying for u16 {
    fn widen(self) -> u128 {
        self as u128
    }
    fn low(value: u128) -> Self {
        value as Self
    }
}
impl Tallying for u32 {
    fn widen(self) -> u128 {
        self as u128
    }
    fn low(value: u128) -> Self {
        value as Self
    }
}
impl Tallying for u64 {
    fn widen(self) -> u128 {
        self as u128
    }
    fn low(value: u128) -> Self {
        value as Self
    }
}
impl Tallying for u128 {
    fn widen(self) -> u128 {
        self
    }
    fn low(value: u128) -> Self {
        value
    }
}
impl Tallying for usize {
    fn widen(self) -> u128 {
        self as u128
    }
    fn low(value: u128) -> Self {
        value as Self
    }
}
