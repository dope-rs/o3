use o3::buffer::{
    pool::{
        CreateError, LayoutError,
        borrowed::{Sections, Tag},
    },
    write::{Commit, Sink as _},
};

#[test]
fn retains_pair() {
    assert!(matches!(
        Sections::<13>::try_new(2, 14),
        Err(CreateError::Layout(LayoutError::CapTooWide))
    ));
    let sections = Sections::<13>::try_new(2, 13).expect("two slots");
    let mut full = sections
        .open()
        .expect("first slot")
        .buffer(b"GET /x")
        .expect("wire");
    let base = full.as_ref().as_ptr();
    let (need, room) = sections
        .open()
        .expect("second slot")
        .try_pair("POST", "0123456789", Tag::First)
        .err()
        .expect("second component")
        .into_parts();
    assert_eq!((need.get(), room), (10, 9));
    let mut pair = sections
        .open()
        .expect("refused slot released")
        .try_pair("POST", "/a", Tag::Third)
        .expect("pair");
    let mut tail = pair.spare();
    tail.write_slice(b"x\0y").expect("tail");
    Commit::commit(tail);
    let compact = pair.freeze();
    assert_eq!(
        compact.parts(),
        ([4, 6, 0], Tag::Third, b"POST/ax\0y".as_slice())
    );
    full.write_slice(b" abc\xff").expect("append");
    let (need, room) = full
        .write_slices([b"ok", b"!"])
        .err()
        .expect("atomic refusal")
        .into_parts();
    assert_eq!((need.get(), room), (1, 0));
    let sealed = full.seal([3, 6, 11], Tag::Second);
    assert_eq!(
        sealed.parts(),
        ([3, 6, 11], Tag::Second, b"GET /x abc\xff".as_slice())
    );
    assert_eq!(sealed.parts().2.as_ptr(), base);
    assert!(sections.open().is_none());
    drop(compact);
    drop(sealed);
    assert_eq!(sections.pool().available(), 2);
}
