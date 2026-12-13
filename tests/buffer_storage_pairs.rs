use o3::{
    buffer::storage::{Shared, range, raw},
    depot::queue::indexed::fifo::raw::{Archive, Pool},
};

#[test]
fn text_pairs() {
    let pool = Pool::try_new(6, (0_u8, 0_u64)).expect("pool");
    let wire = b"\xff\xc3\xa9a\xfe".as_slice();
    for prefixed in [false, true] {
        let mut fields = pool.chain();
        for (span, value) in [((3 << 32) | 1, 42), (0, 7)] {
            if prefixed {
                fields.try_push(1, 2).expect("header");
            }
            fields.try_push(2, span).expect("span");
            fields.try_push(3, value).expect("value");
        }
        let rows = raw::Pairs::try_new(fields, Shared::from(wire), prefixed)
            .ok()
            .expect("pairs");
        let mut iter = rows.iter();
        assert_eq!(iter.len(), 2);
        let first = iter.next().expect("first");
        assert_eq!(first.0.as_ptr(), wire[1..].as_ptr());
        assert_eq!(first, ("é", 42));
        assert_eq!(iter.len(), 1);
        assert_eq!(iter.next(), Some(("", 7)));
        assert_eq!(iter.next(), None);
        assert!(rows.iter().eq([("é", 42), ("", 7)]));
    }

    let mut fields = pool.chain();
    for body in [0, 3, (5 << 32) | 3, 4] {
        fields.try_push(0, body).expect("body");
    }
    let ((fields, source), (index, error)) = raw::Pairs::try_new(fields, Shared::from(wire), false)
        .err()
        .expect("text")
        .into_parts();
    let error = error.expect("utf8");
    assert_eq!(
        (index, error.valid_up_to(), error.error_len()),
        (1, 1, Some(1))
    );
    assert_eq!(source.as_ref().as_ptr(), wire.as_ptr());
    fields.cursor().shift().expect("first").1.set(6 << 32);
    let error = raw::Pairs::try_new(fields, source, false)
        .err()
        .expect("range");
    assert_eq!(error.discard(), (0, None));
}

#[test]
fn staged_pairs() {
    let pool = Pool::try_new(5, (0_u8, 0_u64)).expect("pool");
    let mut fields = pool.chain();
    let bytes = b"\xff\xc3\xa9a".as_slice();
    let first = [1 << 32, (3 << 32) | 1];
    let last = [(4 << 32) | 3, (4 << 32) | 4];
    for span in [u64::MAX, first[0], first[1], last[0], last[1]] {
        fields.try_push(0, span).expect("span");
    }
    let tape = Archive::new(fields.bind(Shared::from(bytes)));
    let mut walk = tape.section().walk(());
    walk.borrow().shift().expect("prefix");
    walk.borrow().save::<0>();
    while walk.borrow().shift().is_some() {}
    walk.borrow().save::<1>();

    let mut scan = raw::Scan::new(tape).try_finish().err().expect("unread");
    let step = scan.try_step().expect("range").expect("first");
    assert_eq!(step.spans(), first);
    assert_eq!(step.values(), [&bytes[..1], &bytes[1..3]]);
    let other = String::from("é");
    let step = step.try_advance(&other).err().expect("foreign");
    let mut later = step.following();
    assert_eq!(
        later.try_next(),
        Ok(Some((last, [&bytes[3..], &bytes[4..]])))
    );
    assert_eq!(later.try_next(), Ok(None));
    let tape = scan.into_inner();
    assert_eq!(tape.section().resume::<1>().next(), Some((0, first[0])));

    let mut scan = raw::Scan::new(tape);
    for foreign in [other.as_str(), &other[..0]] {
        let step = scan.try_step().expect("range").expect("next");
        let text = str::from_utf8(step.values()[1]).expect("text");
        let step = step.try_advance(foreign).err().expect("retry");
        assert!(step.try_advance(text).is_ok());
    }
    assert!(scan.try_step().expect("end").is_none());
    let pairs = scan.try_finish().ok().expect("complete");
    let mut iter = pairs.iter();
    for (field, value) in [(&bytes[..1], &bytes[1..3]), (&bytes[3..], &bytes[4..])] {
        let (key, text) = iter.next().expect("pair");
        assert!(std::ptr::eq(key, field));
        assert!(std::ptr::eq(text.as_bytes(), value));
    }
    assert_eq!(iter.next(), None);
    assert_eq!(iter.next(), None);
}

#[test]
fn rejects_pair_ranges() {
    let pool = Pool::try_new(2, (0_u8, 0_u64)).expect("pool");
    let invalid = range::Error::new(0..2, 1);
    for (spans, fault) in [
        (&[0][..], raw::PairError::Missing),
        (&[2 << 32, 0], raw::PairError::Field(invalid)),
        (&[0, 2 << 32], raw::PairError::Value(invalid)),
    ] {
        let mut fields = pool.chain();
        for &span in spans {
            fields.try_push(0, span).expect("span");
        }
        let source = Shared::from(b"a".as_slice());
        let mut scan = raw::Scan::new(Archive::new(fields.bind(source)));
        assert_eq!(scan.try_step().err(), Some(fault));
        assert!(scan.try_finish().is_err());
    }
}
