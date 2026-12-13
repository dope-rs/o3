pub mod common;

use std::num::NonZero;

use common::buffer::domain::Capacity;
use o3::buffer::storage::text::{InlineNul, Prefixes};

#[test]
fn inline_nul() {
    let middle = [NonZero::<u8>::MAX];
    let name = InlineNul::<4>::try_join(c"a", &middle, c"b").expect("exact fit");
    assert_eq!(name.as_c_str().to_bytes_with_nul(), b"a\xffb\0");
    Capacity(1).rejects(InlineNul::<3>::try_join(c"a", &middle, c"b"), 2);
    let empty = InlineNul::<4>::try_join(c"", &[], c"").expect("empty name");
    assert_eq!(empty.as_c_str().to_bytes_with_nul(), b"\0");
}

#[test]
fn nul_prefixes() {
    let input = Box::<std::ffi::CStr>::from(c"//a///b/");
    let storage = input.as_ptr();
    let mut expected = [c"//a", c"//a///b"].into_iter();
    let owner = Prefixes::try_each::<b'/', ()>(input, |prefix| {
        assert_eq!(prefix.as_ptr(), storage);
        assert_eq!(Some(prefix), expected.next());
        Ok(())
    })
    .expect("walk");
    assert_eq!(expected.next(), None);
    assert_eq!(owner.as_c_str(), c"//a///b/");
    let rejected =
        Prefixes::try_each::<b'/', _>(c"a/b/c".into(), |prefix| Err(prefix.to_bytes().len()))
            .err()
            .expect("first prefix");
    assert_eq!(*rejected.error(), 1);
    assert_eq!(rejected.value().as_c_str(), c"a/b/c");
    let empty = Prefixes::try_each::<b'/', ()>(c"".into(), |_| Err(())).expect("no prefix");
    assert_eq!(empty.as_c_str(), c"");
}
