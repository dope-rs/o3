pub mod common;

use std::io::ErrorKind::WouldBlock;

use common::buffer::scatter::Offer;
use o3::{
    base::num::bounded::raw::U32,
    buffer::{
        bytes::bounded::{MAX, Value},
        raw::{Chunks as _, Scatter as _},
        segments::scatter::{Member, Progress, Storage, Stream as _, Tail},
        storage::Shared,
    },
};

type Bound = U32<0, { MAX as u32 }>;

#[test]
fn scatter_vectors_limits() {
    let mut header = b"abc".as_slice();
    let mut empty = Storage::<0>::default();
    let mut prefix = empty.prefix(Bound::exact::<3>());
    assert!(prefix.append(&mut header).is_break());
    assert!(prefix.body(&mut header, true).is_none());
    assert!(prefix.finish().as_slices().is_empty());

    let mut storage = Storage::<1>::default();
    let mut prefix = storage.prefix(Bound::exact::<0>());
    assert!(prefix.append(&mut header).is_break());
    assert!(prefix.body(&mut header, true).is_none());
    assert_eq!(header, b"abc");

    let mut prefix = storage.prefix(Bound::exact::<4>());
    assert!(prefix.append(&mut header).is_break());
    assert_eq!(prefix.left().get(), 1);
    let mut body = b"d".as_slice();
    assert!(prefix.body(&mut body, true).is_none());
    assert_eq!(body, b"d");
    assert_eq!(prefix.finish().contiguous().expect("sole").bytes(), b"abc");
}

#[test]
fn scatter_vectors_direct() {
    let bytes = *b"abcd";
    let mut storage = Storage::<2>::default();
    let (tail, _) = Tail::try_new(Shared::from(&bytes[1..])).expect("bounded");
    let mut pair = Shared::pair(&tail, &bytes[..1], 0).expect("pair");
    let mut prefix = storage.prefix(Bound::exact::<4>());
    assert!(prefix.body(&mut pair, true).is_none());
    let mut split = prefix.finish().chunks();
    assert_eq!(split.take_bytes(1).next().expect("head").bytes(), b"a");
    assert_eq!(split.take_bytes(3).next().expect("body").bytes(), b"bcd");

    for (size, enabled) in [(3, true), (3, false), (2, true), (4, true)] {
        let mut body = &bytes[..size];
        let mut prefix = storage.prefix(Bound::exact::<3>());
        let direct = prefix.body(&mut body, enabled);
        let vectors = prefix.finish();
        let chunk = if enabled && size == 3 {
            assert_eq!(vectors.bytes().get(), 0);
            assert!(vectors.as_slices().is_empty());
            direct.expect("direct")
        } else {
            assert!(direct.is_none());
            vectors.contiguous().expect("fallback")
        };
        assert_eq!(chunk.bytes().as_ptr(), bytes.as_ptr());
        assert_eq!(chunk.bytes(), &bytes[..size.min(3)]);
        assert_eq!(body, &bytes[size.min(3)..size]);
    }
}

#[test]
fn scatter_vectors_resume() {
    let mut storage = Storage::<4>::default();
    let (slices, cursor, mut retained) = {
        let mut prefix = storage.prefix(Bound::exact::<8>());
        for mut part in [b"ab".as_slice(), b"", b"cd"] {
            assert!(prefix.append(&mut part).is_continue());
        }
        let mut tail = b"efgh".as_slice();
        assert!(prefix.body(&mut tail, true).is_none());
        assert!(prefix.append(&mut b"i".as_slice()).is_break());
        let vectors = prefix.finish();
        assert_eq!(vectors.bytes().get(), 8);
        assert!(vectors.contiguous().is_none());
        assert!(vectors.cursor(9).is_none());
        assert_eq!(vectors.cursor(8).expect("end").remaining(), 0);
        (
            vectors.as_slices(),
            vectors.chunks(),
            vectors.cursor(2).expect("tail"),
        )
    };
    let empty: &[&[u8]] = &[];
    let cases = [
        (0, empty, None, Err(WouldBlock)),
        (8, &[b"ab", b"cd", b"efgh"], Some(slices), Ok(1)),
        (5, &[b"b", b"cd", b"ef"], None, Err(WouldBlock)),
        (5, &[b"b", b"cd", b"ef"], None, Ok(0)),
        (5, &[b"b", b"cd", b"ef"], None, Ok(4)),
        (2, &[b"fg"], None, Ok(1)),
        (1, &[b"g"], None, Ok(9)),
        (8, &[b"h"], None, Ok(1)),
    ];
    let mut other = Storage::<4>::default();
    let mut prefix = other.prefix(Bound::exact::<6>());
    for mut part in [b"ab".as_slice(), b"c", b"def"] {
        let _ = prefix.append(&mut part);
    }
    let boundary = prefix.finish().cursor(1).expect("offset");
    for (mut cursor, offers) in [
        (cursor, cases.as_slice()),
        (
            boundary,
            &[
                (1, &[b"b"], None, Ok(1)),
                (1, &[b"c"], None, Ok(1)),
                (2, &[b"de"], None, Ok(1)),
                (6, &[b"ef"], None, Ok(9)),
            ],
        ),
    ] {
        for &(limit, chunks, original, result) in offers {
            let mut writer = Offer {
                chunks: Some(chunks),
                original,
                result,
            };
            let offered = limit.min(cursor.remaining());
            let written = cursor.write_to(Bound::from_usize(limit).expect("limit"), &mut writer);
            assert_eq!(
                written.map_err(|e| e.kind()),
                result.map(|n| n.min(offered))
            );
            assert!(writer.chunks.is_none());
        }
        assert_eq!(cursor.remaining(), 0);
    }
    let mut take = retained.take_bytes(3);
    let first = take.next().expect("first");
    assert_eq!(take.next().expect("next").bytes(), b"e");
    assert_eq!(first.bytes(), b"cd");
    assert_eq!(retained.remaining(), 3);
}

#[test]
fn tracks_written_prefix() {
    let mut direct = Progress::from(Value::prefix(b"abc"));
    let mut bytes = [0; 2];
    assert_eq!(
        direct
            .write(Bound::exact::<3>(), &mut bytes.as_mut_slice())
            .expect("short"),
        2
    );
    assert_eq!(&bytes, b"ab");
    assert_eq!(direct.consumed().get(), 2);
    assert_eq!(direct.take(usize::MAX).next().expect("tail").bytes(), b"c");
    assert_eq!(direct.consumed().get(), 3);

    let mut storage = Storage::<2>::default();
    let mut prefix = storage.prefix(Bound::exact::<4>());
    assert!(prefix.append(&mut b"ab".as_slice()).is_continue());
    assert!(prefix.append(&mut b"cd".as_slice()).is_break());
    let cursor = prefix.finish().cursor(1).expect("offset");
    let mut input = Progress::from(cursor);
    assert_eq!(input.consumed().get(), 0);
    assert_eq!(input.take(3).next().expect("first").bytes(), b"b");
    for (result, consumed) in [(Err(WouldBlock), 1), (Ok(2), 3)] {
        let mut writer = Offer {
            chunks: Some(&[b"cd"]),
            original: None,
            result,
        };
        let written = input.write(Bound::exact::<2>(), &mut writer);
        assert_eq!(written.map_err(|e| e.kind()), result);
        assert!(writer.chunks.is_none());
        assert_eq!(input.consumed().get(), consumed);
    }
    assert_eq!(input.remaining(), 0);
}
