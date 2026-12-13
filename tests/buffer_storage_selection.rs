use std::{num::NonZero, ptr};

use o3::buffer::{
    pool::{Span, packed},
    storage::{range, raw::Select},
};

#[test]
fn selects_prefix() {
    let wire = b" /one?qbody";
    let first = NonZero::<u32>::MIN;
    let path = first.saturating_add(1);
    let end = first.saturating_add(7);
    let (prefix, cause) = Select::try_new(&wire[..7], [None, Some((end, 1))])
        .err()
        .expect("past prefix")
        .into_parts();
    assert_eq!(cause, range::Error::new(7..8, 7));
    assert!(ptr::eq(prefix, &wire[..7]));
    let mut fields =
        Select::try_new(prefix, [Some((path, 6)), None, Some((end, 0))]).expect("head");
    assert!(fields.narrow::<1>((first, 0)).is_none());
    assert!(fields.narrow::<0>((first, 1)).is_none());
    let route = fields.narrow::<0>((path, 4)).expect("route");
    assert_eq!(route.as_slice(), b"/one");
    assert!(fields.narrow::<0>((path, 5)).is_none());
    let copied = fields.try_copy().expect("copy prefix");
    let source = copied.source().as_ref();
    assert_eq!(source, prefix);
    assert!(copied.view::<1>().is_none());
    let view = copied.borrow();
    for (field, range) in [(view.get::<0>(), 1..5), (view.get::<2>(), 7..7)] {
        assert!(ptr::eq(field.expect("present"), &source[range]));
    }
}

#[test]
fn selects_required() {
    let source = &b"/42"[..];
    let id = (NonZero::<u32>::MIN.saturating_add(1), 2);
    let end = NonZero::<u32>::MIN.saturating_add(3);
    let (wire, error) = Select::try_both(source, [None], [id, (end, 1)])
        .err()
        .expect("past end")
        .into_parts();
    assert!(ptr::eq(source, wire));
    assert_eq!(error, range::Error::new(3..4, 3));
    let fields = Select::try_both(wire, [None], [id, (end, 0)]).expect("matched");
    assert_eq!(fields.extent::<0>(), id);
    assert!(fields.view::<0>().is_none());
    let empty = fields.borrow().exact::<1>();
    assert!(ptr::eq(empty, &source[3..]));
    let copy = fields.try_copy().expect("copy");
    let value = copy.fixed::<0>().try_retain().expect("retain");
    assert!(ptr::eq(value.as_ref(), &copy.source().as_ref()[1..]));
    drop(copy);
    assert_eq!(value.as_ref(), b"42");
}

#[test]
fn retains_pool() {
    let lease = Span::try_new(16).expect("pool");
    let mut owner = packed::Records::<_>::try_new(lease).expect("packed");
    owner
        .try_append([b"X", &[]], [b"abc", &[]], false)
        .expect("record")
        .commit();
    let start = NonZero::<u32>::MIN.saturating_add(packed::LEN as u32 + 1);
    let fields = Select::try_new(owner, [Some((start, 3))]).expect("field");
    let pointer = fields.view::<0>().expect("value").as_slice().as_ptr();
    let fields = fields.freeze().retain();
    assert_eq!(fields.source().get(b"X"), Some(b"abc".as_slice()));
    let fields = fields.into_inner();
    let value = fields.view::<0>().expect("value");
    let retained = value.try_retain().expect("retain");
    drop(fields);
    assert_eq!(retained.as_ref(), b"abc");
    assert_eq!(retained.as_ref().as_ptr(), pointer);
}
