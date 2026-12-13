use o3::buffer::{
    Residency as _,
    bytes::bounded::{Suffix, Value},
    write::Sink as _,
};
use o3::depot::Bounds;

#[test]
fn retains_wire_suffix() {
    let mut bytes = Vec::with_capacity(32);
    bytes.extend_from_slice(b"prefix-wire");
    let base = bytes.as_ptr();
    let capacity = bytes.capacity();
    let len = bytes.len();
    let owner = Value::try_new(bytes).ok().expect("bound");
    let (owner, error) = Suffix::try_bounded(owner, len)
        .err()
        .expect("empty")
        .into_parts();
    assert_eq!(
        error,
        Bounds {
            index: len,
            capacity: len
        }
    );
    let mut packet = Suffix::try_bounded(owner, 7).expect("suffix");
    assert_eq!(packet.resident(), capacity);
    assert_eq!(packet.as_ref(), b"wire");
    packet.as_mut()[0] = b'W';
    let mut suffix = packet.into_inner();
    let mut tail = suffix.append();
    tail.write_slice(b"discard").expect("append");
    tail.rollback();
    assert_eq!(suffix.storage(), b"prefix-Wire");
    suffix.append().write_byte(b'!').expect("append");
    assert_eq!(suffix.as_ref(), b"Wire!");
    let bytes = suffix.into_storage();
    assert_eq!(bytes.as_ptr(), base);
    assert_eq!(bytes, b"prefix-Wire!");
}
