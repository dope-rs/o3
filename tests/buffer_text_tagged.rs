pub mod common;

use common::buffer::domain::Capacity;
use o3::buffer::{
    View, hold,
    storage::text::tagged::{Error, Scan, Step},
};

#[test]
fn retains_tagged_text() {
    let data = b"\xff\xc3\xa9\0Cabc\0N4\0\0";
    let mut scan = Scan::<_, b'C'>::new(View::new(data.as_slice()));
    for pair in [(255, "é"), (b'N', "4")] {
        let Ok(Step::Field(kind, text, next)) = scan.try_next() else {
            panic!("field")
        };
        assert_eq!((kind, text), pair);
        scan = next;
    }
    let Step::End(end) = scan.try_next().expect("terminator") else {
        unreachable!("end")
    };
    assert_eq!(end.fixed(), "abc");
    let source = end.try_bind::<3>().expect("three bytes");
    let owned = Capacity(data.len())
        .try_scope(|budget| {
            let held = source
                .try_hold(budget.any(), hold::Policy::new(0, 1))
                .expect("resident");
            let clone = held.try_clone().expect("retained");
            drop(held);
            clone.try_own().map_err(|(_, error)| error).expect("owned")
        })
        .expect("domain");
    let field = owned.cursor().split().expect("first");
    assert_eq!(field.kind(), 255);
    let (text, rest) = field.text();
    assert_eq!(text, "é");
    let (code, rest) = rest.split().expect("fixed").text();
    assert_eq!(code, "abc");
    let bytes = rest.split().expect("number").bytes();
    let Some((b'4', rest)) = bytes.take().continue_value() else {
        panic!("digit")
    };
    assert!(rest.take().break_value().expect("end").split().is_none());
}

#[test]
fn rejects_malformed_tags() {
    for (data, expected) in [
        (b"Cok\0".as_slice(), Error::Missing(4)),
        (b"Cok\0C\0\0", Error::Duplicate(b'C')),
        (
            b"\0x",
            Error::Trailing {
                offset: 1,
                actual: 1,
            },
        ),
        (
            b"Xabc",
            Error::Terminator {
                kind: b'X',
                offset: 1,
                actual: 3,
            },
        ),
    ] {
        let scan = Scan::<_, b'C'>::new(View::new(data));
        assert_eq!(scan.try_next().err(), Some(expected));
    }
    let scan = Scan::<_, b'C'>::new(View::new(b"Cok\0Cz\xff\0\0"));
    assert!(matches!(
        scan.try_next(),
        Err(Error::Utf8 {
            kind: b'C',
            offset: 6,
            ..
        })
    ));
    let scan = Scan::<_, b'C'>::new(View::new(b"Cok\0\0"));
    let Step::End(end) = scan.try_next().expect("fixed") else {
        unreachable!("end")
    };
    assert_eq!(end.try_bind::<3>().err(), Some(2));
}
