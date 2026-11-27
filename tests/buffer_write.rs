pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::cell::Cell;

use common::{
    alloc::system::Tracker,
    buffer::scatter::Source,
};
use o3::buffer::{
    pool,
    storage::{self, Owned},
    write::{self, Init as _, Sink as _, SpareExt as _, edit},
};

#[test]
fn commits_bounded_edit() {
    let mut lease = pool::Span::try_new(7).expect("seven-byte lease");
    let mut spare = lease.spare();
    assert_eq!(spare.write(b"ab"), 2);
    assert_eq!(spare.as_mut_slice(), b"ab");
    spare.commit();

    let mut edit = lease.try_prefix::<2>(0).expect("initialized prefix");
    *edit.prefix() = *b"AB";
    edit.write_byte(b'c').expect("first byte");
    let mut bounded = edit.bounded();
    let error = bounded
        .write_slices([b"de", b"fgh"])
        .expect_err("second fragment exceeds remaining space");
    let (required, room) = error.into_parts();
    assert_eq!((required.get(), room), (3, 2));
    bounded
        .write_slices([b"de", b"", b"fg"])
        .expect("exact fit");
    bounded.commit();
    edit.commit();
    assert_eq!(lease.as_slice(), b"ABcdefg");
}

#[test]
fn nests_prefix_edits() {
    let mut owner = Owned::try_with(8).expect("nested prefixes and body");
    let mut outer = edit::Edit::try_new(owner.spare(), b"??").expect("outer prefix");
    {
        let mut inner = edit::Edit::try_new(outer.spare(), b"??").expect("inner prefix");
        let (prefix, mut suffix) = inner.parts();
        suffix.write_slice(b"tail").expect("nested body");
        suffix.commit();
        *prefix = *b"IN";
        inner.commit();
    }
    *outer.prefix() = *b"OU";
    outer.commit();
    assert_eq!(owner.as_slice(), b"OUINtail");
}

#[test]
fn keeps_prefixed_edit() {
    let mut owner = Owned::try_with(7).expect("prefix and tail storage");
    let mut writer = owner.spare();
    writer.write_slice(b"ab").expect("staged prefix");
    let Err(error) = edit::Edit::try_new(writer, b"longer") else {
        panic!("prefix shortfall");
    };
    let error = error.into_parts();
    assert_eq!((error.0.get(), error.1), (6, 5));
    assert!(owner.is_empty());
    {
        let mut output = edit::Edit::try_new(owner.spare(), b"??").expect("discarded prefix");
        let mut body = output.bounded();
        body.write_slice(b"lost").expect("discarded tail");
        body.commit();
        *output.prefix() = *b"NO";
    }
    assert!(owner.is_empty());

    let mut writer = owner.spare();
    writer.write_slice(b"ab").expect("staged prefix");
    let mut output = edit::Edit::try_new(writer, b"??").expect("admitted prefix");
    let mut body = output.bounded();
    body.write_slice(b"efg").expect("disjoint tail");
    body.commit();
    assert_eq!(output.len(), 7);
    *output.prefix() = *b"CD";
    output.commit();
    assert_eq!(owner.as_slice(), b"abCDefg");

    let mut empty = Owned::new();
    let mut output = edit::Edit::try_new(empty.spare(), &[]).expect("empty prefix");
    assert!(output.prefix().is_empty());
    assert!(output.is_empty());
    output.bounded().commit();
    output.commit();
    assert!(empty.is_empty());
}

#[test]
fn rollback_keeps_frames() {
    let mut bytes = Vec::with_capacity(64);
    bytes.extend_from_slice(b"header");
    let pointer = bytes.as_ptr();
    let (_, activity) = Tracker::measure(|| {
        let mut payload = write::Append::new(&mut bytes);
        assert!(payload.is_empty());
        payload.write_slice(b"first").expect("first frame");
        {
            let mut frame = payload.append();
            frame.write_byte(0xff).expect("frame type");
            frame.write_slice(&[0x11, 0x22]).expect("frame body");
            frame.try_fill(4, 0).expect("padding");
            assert_eq!(frame.len(), 7);
            frame.rollback();
        }
        assert_eq!(payload.as_ref(), b"first");
        payload.write_slice(b"second").expect("second frame");
        assert_eq!(payload.len(), 11);
    });
    assert_eq!(activity, [0; 4]);
    assert_eq!(bytes, b"headerfirstsecond");
    assert_eq!(bytes.as_ptr(), pointer);
}

#[test]
fn rejects_vector_growth() {
    let mut bytes = b"header".to_vec();
    let pointer = bytes.as_ptr();
    let source = vec![0; bytes.capacity() + 1];
    let error = Tracker::fail_after(0, || bytes.write_slices([b"prefix", &source]));
    assert_eq!(error, Err(o3::alloc::Error::Exhausted));
    let mut append = write::Append::new(&mut bytes);
    assert_eq!(
        append.try_fill(usize::MAX, 0),
        Err(o3::alloc::Error::Overflow)
    );
    assert!(append.is_empty());
    assert_eq!(bytes, b"header");
    assert_eq!(bytes.as_ptr(), pointer);
}

#[test]
fn admission_then_init() {
    let calls = Cell::new(Some(0));
    let source = Source(b"body", &calls);
    let mut owner = storage::Owned::try_with(6).expect("admitted");
    let mut spare = owner.spare();
    spare.write_slice(b"hi").expect("admitted");
    {
        let mut short = spare.bounded();
        short.write_byte(0).expect("staged prefix");
        let error = short.try_init(&source).expect_err("shortfall").into_parts();
        assert_eq!((error.0.get(), error.1), (4, 3));
        assert_eq!(calls.get(), Some(0));
    }
    let mut writer = spare.bounded();
    writer.try_init(&source).expect("admitted");
    writer.commit();
    spare.try_complete().expect("admitted");
    assert_eq!(calls.get(), Some(1));
    assert_eq!(owner.as_slice(), b"hibody");
}

#[test]
fn initializes_slice_prefix() {
    let calls = Cell::new(Some(0));
    let mut bytes = [0; 6];
    let mut out = write::Slice::new(&mut bytes);
    out.write_slice(b"hi").expect("prefix");
    let error = out
        .reborrow()
        .try_init(&Source(b"large", &calls))
        .expect_err("shortfall")
        .into_parts();
    assert_eq!((error.0.get(), error.1), (5, 4));
    assert_eq!((out.len(), calls.get()), (2, Some(0)));
    out.try_init(&Source(b"body", &calls)).expect("admitted");
    out.reborrow()
        .try_init(&Source(b"", &calls))
        .expect("empty initializer");
    assert_eq!(calls.get(), Some(2));
    assert_eq!(out.into_mut(), b"hibody");
}

#[test]
fn publishes_initialized_tail() -> Result<(), &'static str> {
    let mut bytes = Vec::with_capacity(8);
    bytes.extend_from_slice(b"old");
    let pointer = bytes.as_ptr();
    let mut stage = match write::Staged::<_, u32>::try_new(&mut bytes, 4) {
        Ok(stage) => stage,
        Err(_) => return Err("stage admission"),
    };
    assert!(stage.spare().try_tail::<5>(0).is_err());
    assert!(stage.spare().try_tail::<2>(3).is_err());
    assert_eq!(stage.len(), 0);
    for publish in [false, true] {
        let mut spare = match stage.spare().try_tail::<2>(2) {
            Ok(spare) => spare,
            Err(_) => return Err("tail admission"),
        };
        assert!(spare.write_slice(b"long").is_err());
        {
            let mut child = spare.spare();
            assert_eq!(child.write(b"ab"), 2);
            child.commit();
        }
        assert_eq!(spare.as_ref(), b"ab");
        if publish {
            let mut spare = spare.tail(b"xy");
            spare.as_mut_slice().make_ascii_uppercase();
            spare.commit();
        } else {
            std::mem::forget(spare);
        }
        assert_eq!(stage.len(), if publish { 4 } else { 0 });
    }
    assert_eq!(stage.commit(), b"ABXY");
    assert_eq!(bytes, b"oldABXY");
    assert_eq!(bytes.as_ptr(), pointer);
    Ok(())
}
