use o3::buffer::{
    hold::Charge,
    raw::Scatter as _,
    segments::scatter::{ChargedParts, Parts},
    storage::inline,
};

#[test]
fn charged_parts() {
    let body = *b"abc";
    let parts = Parts::new(inline::Bytes::new(), (&body).into(), *b"de");
    let charged = ChargedParts::<8, 2, 5>::from(parts);
    assert_eq!(charged.charge(), Charge::from_commit(5, 10, 2));
    assert_eq!(charged.cursor(2).expect("body").remaining(), 3);

    let end = ChargedParts::<8, 2, 5>::from(*b"abcde");
    assert_eq!(end.charge(), Charge::from_owner(5, 5));
    let mut cursor = end.cursor(3).expect("offset");
    let suffix = cursor.take_bytes(5).next().expect("suffix");
    assert_eq!(suffix.bytes(), b"de");
    assert_eq!(end.cursor(5).expect("end").remaining(), 0);
    assert!(end.cursor(6).is_none());
}
