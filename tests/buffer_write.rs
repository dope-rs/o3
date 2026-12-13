pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::cell::Cell;

use common::{
    alloc::system::Tracker,
    buffer::scatter::{Nested, Pair, Placed, Source},
};
use o3::buffer::{
    pool,
    raw::Initializer,
    storage::{Owned, inline},
    write::{self, Init as _, Sink as _, SpareExt as _, consume::Error, edit},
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
    assert_eq!(edit.write_slices([b"de", b"fgh"]), Error::check(3, 2));
    edit.write_slices([b"de", b"", b"fg"]).expect("exact fit");
    edit.commit();
    assert_eq!(lease.as_slice(), b"ABcdefg");
}

#[test]
fn keeps_prefixed_edit() {
    let mut owner = Owned::try_with(7).expect("prefix and tail storage");
    let mut writer = owner.spare();
    writer.write_slice(b"ab").expect("staged prefix");
    assert_eq!(
        edit::Edit::try_new(writer, b"longer").err(),
        Error::check(6, 5).err()
    );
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
    let idle = Tracker::begin();
    let mut payload = write::Append::new(&mut bytes);
    assert!(payload.as_ref().is_empty());
    payload.write_slice(b"first").expect("first frame");
    assert_eq!(payload.as_ref(), b"first");
    let mut frame = write::Append::new(&mut bytes);
    frame.write_byte(0xff).expect("frame type");
    frame.write_slice(&[0x11, 0x22]).expect("frame body");
    frame.try_fill(4, 0).expect("padding");
    assert_eq!(frame.as_ref().len(), 7);
    frame.rollback();
    assert_eq!(bytes, b"headerfirst");
    let mut payload = write::Append::new(&mut bytes);
    payload.write_slice(b"second").expect("second frame");
    assert_eq!(payload.as_ref(), b"second");
    assert_eq!(payload.as_ref().as_ptr(), pointer.wrapping_add(11));
    idle.finish().assert_idle();
    assert_eq!(bytes, b"headerfirstsecond");
    assert_eq!(bytes.as_ptr(), pointer);
}

#[test]
fn rejects_vector_growth() {
    use o3::alloc;

    let mut bytes = alloc::Global.try_vec(7).expect("header and one byte");
    bytes.extend_from_slice(b"header");
    let pointer = bytes.as_ptr();
    let activity = Tracker::begin();
    let error = Tracker::fail_after(0, || bytes.write_slices([b"x", b"yz"]));
    assert_eq!(error, Err(alloc::Error::Exhausted));
    let mut append = write::Append::new(&mut bytes);
    assert_eq!(append.try_fill(usize::MAX, 0), Err(alloc::Error::Overflow));
    assert!(append.as_ref().is_empty());
    assert_eq!(bytes, b"header");

    let error = Tracker::fail_after(0, || bytes.write_pair(b"x", b"yz"));
    activity.finish().assert_idle();
    assert_eq!(error, Err(alloc::Error::Exhausted));
    assert_eq!(bytes, b"headerx");
    assert_eq!(bytes.as_ptr(), pointer);
}

#[test]
fn admission_then_init() {
    let mut out = Owned::try_with(6).expect("storage");
    let calls = Cell::new(Some(0));
    out.write_slice(b"hi").expect("prefix");
    assert_eq!(out.try_init(&Source(b"large", &calls)), Error::check(5, 4));
    assert_eq!((out.as_ref(), calls.get()), (&b"hi"[..], Some(0)));
    out.try_init(&Source(b"body", &calls)).expect("admitted");
    assert_eq!((out.as_ref(), calls.get()), (&b"hibody"[..], Some(1)));
}

#[test]
fn initializes_slice_prefix() {
    let mut bytes = [0; 6];
    let mut out = write::raw::Slice::new(&mut bytes);
    let calls = Cell::new(Some(0));
    out.write_slice(b"hi").expect("prefix");
    assert_eq!(
        out.reborrow().try_init(&Source(b"large", &calls)),
        Error::check(5, 4)
    );
    assert_eq!((out.len(), calls.get()), (2, Some(0)));
    out.try_init(&Source(b"body", &calls)).expect("body");
    out.reborrow()
        .try_init(&Source(b"", &calls))
        .expect("empty");
    assert_eq!(calls.get(), Some(2));
    assert_eq!(out.into_mut(), b"hibody");
}

#[test]
fn admits_bounded_prefix() {
    fn check(
        [short, slice, inline]: [impl Initializer<usize>; 3],
        calls: &Cell<Option<usize>>,
        expected: usize,
    ) {
        let mut bytes = [0; 4];
        let mut out = write::raw::Slice::new(&mut bytes);
        out.write_byte(b'x').expect("prefix");
        assert_eq!(out.try_init(short), Error::check(5, 3));
        assert_eq!((out.as_ref(), calls.get()), (&b"x"[..], Some(0)));

        let mut bytes = [b'#'; 6];
        let mut out = write::raw::Slice::new(&mut bytes);
        out.write_byte(b'x').expect("prefix");
        out.try_init(slice).expect("slice");
        assert_eq!(out.into_mut(), b"xabcd");
        assert_eq!(&bytes, b"xabcd#");
        assert_eq!(calls.replace(Some(0)), Some(expected));

        let mut out = inline::Bytes::<6>::new();
        out.backing_mut().fill(b'#');
        out.write_byte(b'x').expect("prefix");
        out.try_init(inline).expect("inline");
        assert_eq!(out.as_ref(), b"xabcd");
        assert_eq!(out.backing_mut(), b"xabcd#");
        assert_eq!(calls.get(), Some(expected));
    }

    let calls = Cell::new(Some(0));
    check([Pair, Pair, Pair], &calls, 0);
    check([Nested(&calls), Nested(&calls), Nested(&calls)], &calls, 1);
}

#[test]
fn places_bounded_init() {
    let empty = b"".as_slice();
    for (prefix, body, tail, slack, capacity) in [
        (empty, empty, empty, 0, 0),
        (empty, b"a", empty, 0, 0),
        (empty, b"a", empty, 0, 1),
        (b"x", b"body", b".", 0, 6),
        (b"x", b"bo", b"dy", 1, 6),
        (b"x", empty, b"body.", 2, 7),
        (b"x", b"body.", empty, 3, 9),
    ] {
        let calls = Cell::new(Some(0));
        let mut bytes = [0; 9];
        let mut out = write::raw::Slice::new(&mut bytes[..capacity]);
        out.write_slice(prefix).expect("prefix");
        let source = Placed {
            body: Source(body, &calls),
            tail,
            slack,
        };
        let expected = Error::check(body.len() + tail.len() + slack, capacity - prefix.len());
        assert_eq!(out.try_init(source), expected);
        if expected.is_err() {
            assert_eq!((out.as_ref(), calls.get()), (prefix, Some(0)));
            continue;
        }
        assert_eq!((calls.get(), out.remaining()), (Some(1), slack));
        let pad = &b"!!!"[..slack];
        out.write_slice(pad).expect("slack");
        assert_eq!(out.write_byte(b'!'), Error::check(1, 0));
        assert!(
            out.into_mut()
                .iter()
                .eq([prefix, body, tail, pad].into_iter().flatten())
        );
    }
}

#[test]
fn publishes_tail() {
    let mut bytes = Vec::with_capacity(8);
    bytes.extend_from_slice(b"old");
    let pointer = bytes.as_ptr();
    let mut stage = write::Reserved::<u32>::try_new(&mut bytes, 4)
        .expect("stage")
        .into_staged();
    assert!(stage.spare().try_tail::<5>(0).is_err());
    assert!(stage.spare().try_tail::<2>(3).is_err());
    assert_eq!(stage.len(), 0);
    for publish in [false, true] {
        let Ok(mut spare) = stage.spare().try_tail::<2>(2) else {
            unreachable!("capacity")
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
}

#[test]
fn header_fit() {
    let mut span = pool::Span::try_new(4).expect("span");
    let mut parent = span.spare();
    parent.write_byte(b'p').expect("prefix");
    assert_eq!(
        write::raw::Header::<4>::try_new(&mut parent).err(),
        Error::check(4, 3).err()
    );
    assert_eq!((parent.as_ref(), parent.remaining()), (&b"p"[..], 3));
    write::raw::Header::try_new(&mut parent)
        .expect("exact")
        .commit(*b"abc");
    write::Commit::commit(parent);
    assert_eq!(span.as_slice(), b"pabc");
}

#[test]
fn header_body() {
    let mut span = pool::Span::try_new(9).expect("two headers");
    let mut parent = span.spare();
    parent.write_byte(b'p').expect("prefix");
    let mut header = unsafe { write::raw::Header::<4>::new(&mut parent) };
    for byte in *b"axb" {
        let mut child = header.spare();
        child.write_byte(byte).expect("child");
        if byte != b'x' {
            write::Commit::commit(child);
        }
    }
    header.commit(*b"HEAD");
    assert_eq!(parent.as_ref(), b"pHEADab");

    {
        let mut header = write::raw::Header::<1>::try_new(&mut parent).expect("last header");
        let mut child = header.spare();
        child.write_byte(b'c').expect("last byte");
        write::Commit::commit(child);
    }
    assert_eq!(parent.len(), 7);
    write::Commit::commit(parent);
    assert_eq!(span.as_slice(), b"pHEADab");
}
