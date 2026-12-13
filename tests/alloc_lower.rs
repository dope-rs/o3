pub mod common;

use common::alloc::system::Tracker;
use o3::alloc::{Exhausted, Global};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn lowers_ascii() {
    let source = "AZ@|Æ한글x";
    let (result, usage) = Tracker::measure(|| Global.try_lower(source));
    assert_eq!(usage, [1, source.len(), 0, 0]);
    assert_eq!(result.expect("text"), "az@|Æ한글x");
    assert_eq!(Global.try_lower_u8(b"X-\xff").expect("bytes"), b"x-\xff");
    let empty = Tracker::assert_idle(|| Global.try_lower(""));
    assert!(empty.expect("empty").is_empty());
    let failed = Tracker::fail_after(0, || Global.try_lower(source));
    assert_eq!(failed, Err(Exhausted));
}
