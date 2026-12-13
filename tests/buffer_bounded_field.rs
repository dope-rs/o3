pub mod common;

use common::alloc::system::Tracker;
use o3::{alloc, buffer::bytes::bounded};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn retains_field() {
    const INPUT: &[u8] = b"x=abcd,extra";
    let data = INPUT.to_vec();
    for end in [1, 4, 5, 13] {
        assert!(bounded::raw::Field::<_, 2, 3>::try_new(&data, end, ()).is_none());
    }
    let source = bounded::raw::Field::<_, 2, 3, _>::try_new(&data, 6, 9u32).expect("suffix");
    assert_eq!(source.data(), 9);
    let (bytes, field, prefix) = source.parts();
    assert!(std::ptr::eq(bytes, data.as_slice()));
    assert_eq!(prefix.as_ptr(), field.as_ptr());
    assert_eq!(field, b"abcd");
    let failed = Tracker::fail_after(0, || source.try_copy());
    assert!(matches!(failed, Err(alloc::Exhausted)));
    let (retained, activity) = Tracker::measure(|| source.try_copy());
    assert_eq!(activity, [1, INPUT.len(), 0, 0]);
    let retained = retained.expect("retry");
    drop(data);
    let (bytes, field, prefix) = retained.parts();
    assert_eq!(bytes, INPUT);
    assert!(std::ptr::eq(field, &bytes[2..6]));
    assert_eq!(prefix, b"abc");
    assert_eq!(prefix.as_ptr(), field.as_ptr());
}
