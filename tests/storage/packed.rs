use core::num::NonZero;

use o3::buffer::pool::{
    self,
    packed::{
        Records,
        fold::{self, Capture, Cursor},
    },
};

#[test]
fn folds_records() {
    fn octet(high: u8, low: u8) -> Option<u8> {
        match (high, low) {
            (b'C', b'3') => Some(0xc3),
            (b'A', b'9') => Some(0xa9),
            _ => None,
        }
    }
    let empty = Records::<_, 16>::try_new(pool::Span::try_new(16).expect("slot")).expect("prefix");
    let absent = Cursor::new(empty).freeze();
    assert_eq!(absent.as_str(), None);
    assert_eq!(absent.records().present::<false>(), None);
    assert!(absent.records().second().is_empty());
    let pool = pool::Pool::try_new(1, 32).expect("pool");
    let mut empty = Records::<_, 16>::try_new(pool.acquire().expect("slot")).expect("prefix");
    empty
        .try_append([b"x", b""], [b"", b""], false)
        .expect("empty")
        .commit();
    let mut cursor = Cursor::new(empty);
    cursor
        .field()
        .expect("field")
        .expect("x")
        .repair::<b'%'>(octet)
        .expect("empty");
    assert_eq!(cursor.freeze().as_str(), Some(""));
    assert_eq!(pool.available(), 1);
    let mut owner =
        Records::<_, 17>::try_new(pool::Span::try_new(200).expect("slot")).expect("prefix");
    for (name, value) in [
        (b"x", b"skip".as_slice()),
        (b"y", b"abort"),
        (b"j", &[b'_'; 67]),
        (b"v", b"abc"),
        (b"t", b"%C3%A9"),
        (b"z", b"end"),
    ] {
        owner
            .try_append([name, &[]], [value, &[]], name == b"j")
            .expect("capacity")
            .commit();
    }
    let address = owner.owner().as_slice().as_ptr();
    let mut cursor = Cursor::new(owner);
    assert_eq!(
        cursor.field().expect("next").expect("skip").parts::<1>().1,
        b"x"
    );
    let edit = cursor.field().expect("next").expect("abort").edit();
    assert!(matches!(
        edit.finish(usize::MAX, Capture::First),
        Err(fold::Error::Length(usize::MAX))
    ));
    let chain = cursor.field().expect("next").expect("joined").edit().join();
    let mut part = chain
        .part(NonZero::new(66).expect("input"), 64)
        .expect("room");
    let (bytes, source, dst) = part.parts();
    assert_eq!(source.len(), 65);
    bytes[dst..dst + 64].fill(b'q');
    let mut tail = part
        .more()
        .part(NonZero::<usize>::MIN, 0)
        .expect("empty")
        .tail();
    assert!(tail.parts().1.is_empty());
    tail.finish(0).expect("commit");
    let mut edit = cursor.field().expect("next").expect("value").edit();
    let (bytes, source) = edit.parts();
    bytes[0] = bytes[source.end - 1];
    edit.finish(1, Capture::Second).expect("capture");
    cursor
        .field()
        .expect("next")
        .expect("text")
        .repair::<b'%'>(octet)
        .expect("repair");
    let mut field = cursor.field().expect("next").expect("last");
    field.parts::<1>().0[0] = 7;
    field.keep(Capture::None).expect("keep");
    assert!(cursor.field().expect("end").is_none());
    let text = cursor.freeze();
    assert_eq!(text.as_str(), Some("é"));
    let records = text.records();
    assert_eq!(records.present::<false>(), Some(b"c".as_slice()));
    assert_eq!(records.second(), b"c");
    assert_eq!(records.suffix::<1>().as_ptr(), address.wrapping_add(16));
    assert_eq!(records.suffix::<1>(), &[7]);
    let mut iter = fold::Records::entries(Some(records));
    let first = iter.next().expect("expanded");
    assert!(first.flag);
    assert_eq!(first.value, &[b'q'; 64]);
    for expected in [b"".as_slice(), b"", b"c", "é".as_bytes(), b"end"] {
        assert_eq!(iter.next().expect("part").value, expected);
    }
    assert!(iter.next().is_none());
}
