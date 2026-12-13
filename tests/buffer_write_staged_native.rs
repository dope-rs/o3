use o3::{
    alloc::Global,
    buffer::write::{Reserved, Sink as _},
};

#[test]
fn limits_staged_suffix() {
    use o3::buffer::write::raw::Slice;

    let mut bytes = Global.try_vec(9).expect("backing");
    bytes.extend_from_slice(b"old");
    let base = bytes.as_ptr();
    {
        let mut stage = Reserved::from(&mut bytes).into_staged();
        let mut out = Slice::from((&mut stage, 1));
        out.write_byte(b'x').expect("unpublished");
    }
    assert_eq!(bytes, b"old");
    let mut stage = Reserved::try_new(&mut bytes, 4usize)
        .expect("narrower reservation")
        .into_staged();
    stage.write_byte(b'a').expect("prefix");
    let mut out = Slice::from((&mut stage, 2));
    out.write_byte(b'b').expect("partial");
    assert!(out.write_slice(b"cd").is_err());
    assert_eq!(out.into_mut(), b"ab");
    assert_eq!(Slice::from((&mut stage, 0)).remaining(), 0);
    let mut out = Slice::from((&mut stage, usize::MAX));
    assert_eq!(out.remaining(), 2);
    out.write_slice(b"cd").expect("remaining");
    assert_eq!(stage.commit(), b"abcd");
    assert_eq!(bytes, b"oldabcd");
    assert_eq!(bytes.as_ptr(), base);
}
