use std::cell;

use o3::alloc;

pub struct Bytes(pub cell::RefCell<Vec<u8>>);

impl alloc::Blank for Bytes {
    const BLANK: Self = Self(cell::RefCell::new(Vec::new()));
}
