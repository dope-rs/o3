use crate::proof::{range, width};

pub trait Domain: width::Tallying {
    type Limit: range::Clause;
}

impl Domain for u8 {
    type Limit = range::Degree<{ u8::MAX as usize }>;
}
impl Domain for u16 {
    type Limit = range::Degree<{ u16::MAX as usize }>;
}
impl Domain for u32 {
    type Limit = range::Degree<{ u32::MAX as usize }>;
}
impl Domain for u64 {
    type Limit = range::Degree<{ u64::MAX as usize }>;
}
impl Domain for usize {
    type Limit = range::Degree<{ usize::MAX }>;
}
