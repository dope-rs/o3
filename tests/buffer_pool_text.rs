use o3::buffer::pool::{Repair, RepairError};

#[test]
fn retained_repair() {
    let mut bytes = *b"xxabc$\xc0\x03\xa9\xe2\x82X\xed\xa0\x80\xf4\x90\x80\x80";
    assert!(matches!(
        Repair::try_new(&mut bytes, 2..3, 3),
        Err(RepairError::Bounds { destination: 3, .. })
    ));
    let end = bytes.len();
    let range = Repair::try_new(&mut bytes, 2..end, 1)
        .expect("repair")
        .decode::<b'$'>(u8::checked_add);
    let text = "abcé??X???????";
    assert_eq!(range, 1..1 + text.len());
    assert_eq!(&bytes[range], text.as_bytes());
}
