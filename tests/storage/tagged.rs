use o3::buffer::{Residency as _, bytes::bounded::Value, pool, storage::Tagged, write::Sink as _};

#[test]
fn preserves_tagged_owner() {
    let layout = pool::Width::<8>::new(1).expect("layout");
    let pool = pool::Pool::try_from(layout).expect("pool");
    let mut cursor = pool.cursor().expect("one slot");
    cursor.write_slice(b"query").expect("fits");
    let address = cursor.as_ref().as_ptr();
    let tag = (7u16, 42u64);
    let Ok(owner) = Value::try_new(Tagged::new(cursor, tag)) else {
        panic!("bounded");
    };
    assert_eq!(owner.as_ref(), b"query");
    assert_eq!(owner.as_ref().as_ptr(), address);
    assert_eq!(owner.resident(), 8);
    let packet = owner.into_inner();
    assert_eq!(packet.tag(), &tag);
    let (cursor, returned) = packet.into_parts();
    assert_eq!(returned, tag);
    assert_eq!(pool.available(), 0);
    drop(cursor);
    assert_eq!(pool.available(), 1);
}
