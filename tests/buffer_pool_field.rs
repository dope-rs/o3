use o3::buffer::{
    pool,
    write::{Sink as _, edit},
};

#[test]
fn keeps_field() {
    let mut lease = pool::Span::try_new(14).expect("space for one field");
    lease.try_append(b"old").expect("preceding bytes").commit();
    let base = lease.as_slice().as_ptr();
    let mut field = pool::Field::from(lease);
    field.try_begin(*b"tag----").expect("prefix fits");
    assert_eq!(field.value(), (10..10, b"".as_slice()));
    let mut first = field.try_edit().expect("prefix admitted");
    first.write_slice(b"ab").expect("first fragment");
    first.commit();
    let (need, room) = field
        .try_begin(*b"another")
        .err()
        .expect("prefix cannot fit")
        .into_parts();
    assert_eq!((need.get(), room), (7, 2));
    assert_eq!(field.value(), (10..12, b"ab".as_slice()));
    let mut last = field.try_edit().expect("same field after refusal");
    last.write_slice(b"cd").expect("last fragment");
    *last.prefix() = *b"tag0004";
    last.commit();
    assert_eq!(field.owner().as_slice(), b"oldtag0004abcd");
    assert_eq!(field.cancel().expect("pending field").as_slice(), b"old");
    assert!(field.cancel().is_none());
    field.try_begin(*b"tag0000").expect("reuse slot");
    field.reset().try_append(b"next").expect("fits").commit();
    assert!(matches!(
        field.try_edit(),
        Err(edit::Error {
            offset: 0,
            width: 7,
            len: 0,
        })
    ));
    let lease = field.into_span();
    assert_eq!(lease.as_slice().as_ptr(), base);
    assert_eq!(lease.as_slice(), b"oldtag0000next");
}
