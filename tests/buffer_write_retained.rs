use o3::buffer::write::{Retained, Sink as _, consume};

#[test]
fn resumes_header() {
    let mut header = Retained::<4>::default();
    let original = header.as_ref().as_ptr();
    assert_eq!(header.written::<4>().get(), 0);
    header.writer().write_slice(b"ab").expect("prefix");
    header.truncate(3);
    let mark = header.written::<4>();
    assert_eq!(mark.get(), 2);
    let mut out = header.writer();
    assert_eq!(out.write_pair(b"c", b"de"), consume::Error::check(2, 1));
    assert_eq!(header.writer().as_ref(), b"abc");
    header.truncate(mark.into_usize());
    header.writer().write_slice(b"XY").expect("exact tail");
    assert_eq!(header.written::<4>().get(), 4);
    let prefix = header.writer().into_mut();
    assert_eq!(prefix.as_ptr(), original);
    assert_eq!(prefix, b"abXY");
    let prefix = header.prefix();
    assert_eq!(prefix.as_slice().as_ptr(), original);
    assert_eq!(prefix.try_get(1..4).expect("partial").as_slice(), b"bXY");
    assert_eq!(prefix.try_get(4..4).expect("empty").as_slice(), b"");
    assert!(prefix.try_get(4..5).is_err());
}
