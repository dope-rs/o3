pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::cell::Cell;

use common::{
    alloc::system::Tracker,
    buffer::scatter::{Pair, Placed, Source},
};
use o3::buffer::{
    pool,
    storage::{self, Owned, inline},
    write::{self, Init as _, Sink as _, SpareExt as _, edit},
};

#[test]
fn commits_bounded_edit() {
    let mut lease = pool::Span::try_new(7).expect("seven-byte lease");
    let mut spare = lease.spare();
    assert_eq!(spare.write(b"ab"), 2);
    assert_eq!(spare.as_mut_slice(), b"ab");
    write::Commit::commit(spare);

    let mut edit = lease.try_prefix::<2>(0).expect("initialized prefix");
    *edit.prefix() = *b"AB";
    edit.write_byte(b'c').expect("first byte");
    assert!(matches!(edit.write_slices([b"de", b"fgh"]), Err(error)
        if { let (required, room) = error.into_parts(); (required.get(), room) == (3, 2) }));
    edit.write_slices([b"de", b"", b"fg"]).expect("exact fit");
    edit.commit();
    assert_eq!(lease.as_slice(), b"ABcdefg");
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
        output.write_slice(b"lost").expect("discarded tail");
        *output.prefix() = *b"NO";
    }
    assert!(owner.is_empty());

    let mut writer = owner.spare();
    writer.write_slice(b"ab").expect("staged prefix");
    let mut output = edit::Edit::try_new(writer, b"??").expect("admitted prefix");
    output.write_slice(b"efg").expect("disjoint tail");
    assert_eq!(output.len(), 7);
    *output.prefix() = *b"CD";
    output.commit();
    assert_eq!(owner.as_ref(), b"abCDefg");

    let mut empty = Owned::<()>::default();
    let mut output = edit::Edit::try_new(empty.spare(), &[]).expect("empty prefix");
    assert!(output.prefix().is_empty());
    assert_eq!(output.len(), 0);
    output.commit();
    assert!(empty.is_empty());
}

#[test]
fn rollback_keeps_frames() {
    let mut bytes = Vec::with_capacity(64);
    bytes.extend_from_slice(b"header");
    let pointer = bytes.as_ptr();
    Tracker::assert_idle(|| {
        let mut payload = write::Append::new(&mut bytes);
        assert!(payload.as_ref().is_empty());
        payload.write_slice(b"first").expect("first frame");
        assert_eq!(payload.as_ref(), b"first");
        {
            let mut frame = write::Append::new(&mut bytes);
            frame.write_byte(0xff).expect("frame type");
            frame.write_slice(&[0x11, 0x22]).expect("frame body");
            frame.try_fill(4, 0).expect("padding");
            assert_eq!(frame.as_ref().len(), 7);
            frame.rollback();
        }
        assert_eq!(bytes, b"headerfirst");
        let mut payload = write::Append::new(&mut bytes);
        payload.write_slice(b"second").expect("second frame");
        assert_eq!(payload.as_ref(), b"second");
        assert_eq!(payload.as_ref().as_ptr(), pointer.wrapping_add(11));
    });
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
    assert!(append.as_ref().is_empty());
    assert_eq!(bytes, b"header");
    assert_eq!(bytes.as_ptr(), pointer);
}

#[test]
fn admission_then_init() {
    let calls = Cell::new(Some(0));
    let mut owner = storage::Owned::try_with(6).expect("admitted");
    owner.write_slice(b"hi").expect("admitted");
    assert!(
        matches!(owner.try_init(&Source(b"large", &calls)), Err(error)
        if { let (required, room) = error.into_parts(); (required.get(), room) == (5, 4) })
    );
    assert_eq!((owner.as_ref(), calls.get()), (&b"hi"[..], Some(0)));
    owner.try_init(&Source(b"body", &calls)).expect("admitted");
    assert_eq!(calls.get(), Some(1));
    assert_eq!(owner.as_ref(), b"hibody");
}

#[test]
fn initializes_slice_prefix() {
    let calls = Cell::new(Some(0));
    let mut bytes = [0; 6];
    let mut out = write::raw::Slice::new(&mut bytes);
    out.write_slice(b"hi").expect("prefix");
    assert!(
        matches!(out.reborrow().try_init(&Source(b"large", &calls)), Err(error)
        if { let (required, room) = error.into_parts(); (required.get(), room) == (5, 4) })
    );
    assert_eq!((out.len(), calls.get()), (2, Some(0)));
    out.try_init(&Source(b"body", &calls)).expect("admitted");
    out.reborrow()
        .try_init(&Source(b"", &calls))
        .expect("empty initializer");
    assert_eq!(calls.get(), Some(2));
    assert_eq!(out.into_mut(), b"hibody");
}

#[test]
fn admits_bounded_prefix() {
    let mut bytes = [b'#'; 6];
    let mut out = write::raw::Slice::new(&mut bytes);
    out.write_byte(b'x').expect("prefix");
    out.bounded(Pair).expect("admitted bound");
    assert_eq!(out.into_mut(), b"xabcd");
    assert_eq!(&bytes, b"xabcd#");

    let mut inline = inline::Bytes::<6>::new();
    inline.backing_mut().fill(b'#');
    inline.write_byte(b'x').expect("prefix");
    inline.bounded(Pair).expect("admitted bound");
    assert_eq!(inline.as_ref(), b"xabcd");
    assert_eq!(inline.backing_mut(), b"xabcd#");

    let mut bytes = [0; 4];
    let mut out = write::raw::Slice::new(&mut bytes);
    out.write_byte(b'x').expect("prefix");
    let Err(error) = out.bounded(Pair) else {
        unreachable!("capacity")
    };
    let (required, room) = error.into_parts();
    assert_eq!((required.get(), room, out.as_ref()), (5, 3, &b"x"[..]));
}

#[test]
fn places_bounded_init() {
    let calls = Cell::new(Some(0));
    let placed = |body: &'static [u8], tail: &'static [u8], slack| Placed {
        body: Source(body, &calls),
        tail,
        slack,
    };
    let mut out = write::raw::Slice::new(&mut []);
    out.bounded(placed(b"", b"", 0)).expect("empty bound");
    assert_eq!((out.len(), calls.replace(Some(0))), (0, Some(1)));
    let Err(error) = out.bounded(placed(b"a", b"", 0)) else {
        unreachable!("capacity")
    };
    let (required, room) = error.into_parts();
    assert_eq!((required.get(), room, calls.get()), (1, 0, Some(0)));

    let mut bytes = [0; 1];
    let mut out = write::raw::Slice::new(&mut bytes);
    out.bounded(placed(b"a", b"", 0)).expect("one byte");
    assert_eq!(out.into_mut(), b"a");

    for (capacity, body, tail, slack) in [
        (6, &b"body"[..], &b"."[..], 0),
        (6, b"bo", b"dy", 1),
        (7, b"", b"body.", 2),
        (9, b"body.", b"", 3),
    ] {
        calls.set(Some(0));
        let mut expected = [0; 9];
        let mut direct = write::raw::Slice::new(&mut expected);
        direct.write_byte(b'x').expect("prefix");
        direct.try_init(&Source(body, &calls)).expect("body");
        direct.write_slice(tail).expect("tail");
        let expected = direct.into_mut();

        let mut bytes = [0; 9];
        let mut out = write::raw::Slice::new(&mut bytes[..capacity]);
        out.write_byte(b'x').expect("prefix");
        let source = placed(body, tail, slack);
        let short = write::raw::Bounded::limit(&source) + 1 - capacity;
        if short == 0 {
            out.bounded(source).expect("exact fit");
            assert_eq!(calls.get(), Some(2));
            assert_eq!(out.len(), 1 + body.len() + tail.len());
            out.write_slice(&b"!!!"[..slack]).expect("slack remains");
            assert!(out.write_byte(b'!').is_err());
            assert_eq!(&out.into_mut()[..expected.len()], &*expected);
        } else {
            let Err(error) = out.bounded(source) else {
                unreachable!("capacity")
            };
            let (required, room) = error.into_parts();
            assert_eq!((required.get(), room), (capacity + short - 1, capacity - 1));
            assert_eq!((out.as_ref(), calls.get()), (&b"x"[..], Some(1)));
        }
    }
}

#[test]
fn publishes_tail() -> Result<(), &'static str> {
    let mut bytes = Vec::with_capacity(8);
    bytes.extend_from_slice(b"old");
    let pointer = bytes.as_ptr();
    let mut stage = match write::Reserved::<u32>::try_new(&mut bytes, 4) {
        Ok(reserved) => reserved.into_staged(),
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
            write::Commit::commit(child);
        }
        assert_eq!(spare.as_ref(), b"ab");
        if publish {
            let mut spare = spare.tail(b"xy");
            spare.as_mut_slice().make_ascii_uppercase();
            write::Commit::commit(spare);
        }
        assert_eq!(stage.len(), if publish { 4 } else { 0 });
    }
    assert_eq!(stage.commit(), b"ABXY");
    assert_eq!(bytes, b"oldABXY");
    assert_eq!(bytes.as_ptr(), pointer);
    Ok(())
}
