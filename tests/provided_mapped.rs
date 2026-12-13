pub mod common;

use std::{num::NonZero, ptr::NonNull};

use common::buffer::provided::Layout;
use o3::{
    buffer::storage::provided::native::raw::{Context as _, Offered},
    depot::raw::Proof,
};

#[test]
fn mapped_selection() {
    let mut page = *b"abcdefgh";
    let extent = NonZero::new(page.len()).expect("extent");
    let base = NonNull::from(&mut page).cast::<u8>();
    let mut offered = Offered::new(unsafe { Proof::initialized((base, extent, Layout)) });
    assert_eq!(offered.mapping().as_ptr(), base.as_ptr().cast_const());
    assert!(offered.select(2).is_none());
    let selected = offered.select(1).expect("last");
    assert!(selected.bytes(5).is_none());
    let bytes = selected.bytes(4).expect("retry");
    unsafe { base.as_ptr().write(b'A') };
    assert_eq!(bytes, b"efgh");
    let start = bytes.as_ptr();
    let index = selected.into_index();
    assert_eq!(index, 1);
    let mapped = offered.into_mapped();
    assert_eq!(
        mapped.buffer_ptr(index, mapped.resident()).cast_const(),
        start
    );
    assert_eq!(mapped.into_parts(), (base, extent));
}
