use o3::{
    buffer::{
        bytes::bounded::Value,
        storage::inline::Prefix,
        write::{self, Sink as _, consume},
    },
    depot::array::Len,
};

#[test]
fn publishes_prefix() {
    assert_eq!(size_of::<Prefix<14>>(), 15);
    let mut prefix = Prefix::<14>::from_parts(*b"123456789", Value::<_, 5>::prefix(b"ab"));
    assert_eq!(prefix.as_ref(), b"123456789ab");
    let limit = Len::exact::<7>();
    prefix
        .try_write(limit, |mut out| out.write_slice(b"xy"))
        .expect("short body");
    assert_eq!(prefix.as_ref(), b"xy");
    let (required, room) = prefix
        .try_write(limit, |mut out| out.write_pair(b"abcdef", b"gh"))
        .err()
        .expect("second write exceeds limit")
        .into_parts();
    assert_eq!((required.get(), room), (2, 1));
    assert!(prefix.as_ref().is_empty());
    prefix
        .try_spare(limit, |mut out| {
            let mut header = write::raw::Header::try_new(&mut out)?;
            let mut body = header.spare();
            body.write_slice(b"ok")?;
            body.try_complete()?;
            header.commit(*b"head:");
            out.try_complete().map_err(consume::Error::from)
        })
        .expect("framed body");
    assert_eq!(prefix.as_ref(), b"head:ok");
}
