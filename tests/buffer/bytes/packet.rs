use o3::{
    base::Either,
    buffer::{Residency as _, bytes::bounded::Value},
    mem,
};

#[test]
fn takes_queued_packet() {
    use o3::buffer::bytes::bounded::raw::Branch as _;

    let bytes = Vec::from(&b"data"[..]);
    let address = bytes.as_ptr();
    let capacity = bytes.capacity();
    let mut pending = mem::raw::Storage::filled((7_u8, bytes), ());
    let (key, packet) = Value::try_take(pending.occupied().expect("packet")).expect("fits");
    assert_eq!(key, 7);
    assert!(pending.get().is_none());
    let mut packet = packet.left::<Vec<u8>>().right::<Vec<u8>>();
    assert_eq!(packet.resident(), capacity);
    assert_eq!(packet.as_ref().as_ptr(), address);
    packet.as_mut()[0] = b'D';
    let Either::Right(Either::Left(bytes)) = packet.into_inner() else {
        panic!("branch")
    };
    assert_eq!(bytes, b"Data");
}
