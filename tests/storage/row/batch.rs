use std::num::NonZero;

use o3::buffer::storage::raw::{Names, Tagged};

#[test]
fn tagged_and_names() {
    let mut wire = [0; 20];
    wire[1..5].copy_from_slice(&1u32.to_ne_bytes());
    wire[10..14].copy_from_slice(&2u32.to_ne_bytes());
    wire[14..18].copy_from_slice(&2u32.to_ne_bytes());
    wire[18..].copy_from_slice(b"b\0");
    let mut items = unsafe { Tagged::<1, 5, 9>::new(&wire) };
    assert_eq!(items.next(), Some((NonZero::<u32>::MIN, b"".as_slice())));
    let (tag, payload) = items.next().expect("second");
    assert_eq!((tag.get(), payload), (2, b"b\0".as_slice()));
    assert_eq!(payload.as_ptr(), wire[18..].as_ptr());
    assert_eq!(items.next(), None);

    let mut names = Names::<16, 1, 3, 4>::try_new().expect("storage");
    let mut fill = names.entry().err().expect("empty");
    let bytes = fill.buffer();
    for (start, kind, name) in [(0, 4, b'a'), (8, 8, b'b')] {
        bytes[start + 1..start + 3].write_copy_of_slice(&8u16.to_ne_bytes());
        bytes[start + 3..start + 6].write_copy_of_slice(&[kind, name, 0]);
    }
    let address = bytes.as_ptr();
    let first = unsafe { fill.commit(NonZero::new(16).expect("batch")) };
    assert_eq!(first, (4, c"a"));
    assert_eq!(first.1.as_ptr(), address.wrapping_add(4).cast());
    assert_eq!(names.entry().ok(), Some((8, c"b")));
    {
        let mut failed = names.entry().err().expect("exhausted");
        failed.buffer()[4].write(b'c');
    }
    let mut refill = names.entry().err().expect("retry");
    assert_eq!(refill.buffer().as_ptr(), address);
    let next = unsafe { refill.commit(NonZero::new(8).expect("record")) };
    assert_eq!(next, (4, c"c"));
    assert!(names.entry().is_err());
}
