pub mod common;

use common::buffer::domain::{Capacity, Domain};
use o3::buffer::storage::text::{
    nested::{Error, Span, Value},
    packed::{Records, ShortError},
};

#[test]
fn nested_keys() {
    let data = [
        1, b'p', 0, 0, 0, 50, 2, 0xce, 0xb1, 10, 0, 0, 0, 40, 11, 0, 0, 0, 9, 1, b'k', 9, 0, 0, 0,
        2, 0, 0xff, 0, 1, 200, 2, 1, 2, 4, 1, 2, 3, 4, 8, 1, 2, 3, 4, 5, 6, 7, 8, 5, 2, 0, 0, 0, 3,
        0, 0, 1, b'q',
    ];
    let mut records = Records::<_, 2, Span<Domain>>::new(data.as_slice());
    assert!(records.table().is_none());
    let mut scan = records.scan();
    assert_eq!(scan.try_short::<0>(), Ok("p"));
    assert_eq!(scan.try_table::<3, 10>(), Ok(()));
    assert_eq!(scan.try_short::<1>(), Ok("q"));
    assert_eq!(scan.remaining(), 0);
    Capacity(data.len()).scope(|budget| {
        let copy = records.try_copy(budget.any()).expect("retain");
        let mut table = copy.table().expect("table");
        let Some(("α", Value::Array(10, mut array))) = table.next() else {
            panic!("array")
        };
        assert!(matches!(table.next(), Some(("", Value::Empty(0)))));
        assert!(table.next().is_none());
        let Some(Value::Table(11, mut inner)) = array.next() else {
            panic!("table")
        };
        let mut fork = inner;
        assert!(matches!(
            inner.next(),
            Some(("k", Value::Bytes(9, &[0, 0xff])))
        ));
        assert!(inner.is_empty());
        assert!(fork.next().is_some());
        assert!(matches!(array.next(), Some(Value::Empty(0))));
        assert!(matches!(array.next(), Some(Value::One(1, 200))));
        assert!(matches!(array.next(), Some(Value::Two(2, [1, 2]))));
        assert!(matches!(array.next(), Some(Value::Four(4, [1, 2, 3, 4]))));
        assert!(matches!(
            array.next(),
            Some(Value::Eight(8, [1, 2, 3, 4, 5, 6, 7, 8]))
        ));
        assert!(matches!(
            array.next(),
            Some(Value::Split(5, 2, [0, 0, 0, 3]))
        ));
        assert!(array.next().is_none());
    });
}

#[test]
fn rejects_nested() {
    for (bytes, error) in [
        (
            [0, 0, 0, 8, 0, 11, 0, 0, 0, 2, 0, 255].as_slice(),
            Error::Tag {
                offset: 11,
                actual: 255,
            },
        ),
        (
            &[0, 0, 0, 8, 0, 11, 0, 0, 0, 3, 0, 0],
            Error::Read {
                start: 6,
                offset: 4,
                requested: 3,
                remaining: 2,
            },
        ),
        (
            &[0, 0, 0, 3, 1, 0, 0],
            Error::Key {
                offset: 4,
                error: ShortError::Nul(5),
            },
        ),
    ] {
        let mut records = Records::<_, 0, Span<Domain>>::new(bytes);
        let mut scan = records.scan();
        assert_eq!(scan.try_table::<2, 2>(), Err(error));
        assert_eq!(scan.offset(), 0);
        assert!(records.table().is_none());
    }
    let data = [0, 0, 0, 4, 2, 0, 0xff, 0];
    let mut records = Records::<_, 0, Span<Domain>>::new(data.as_slice());
    assert!(matches!(
        records.scan().try_table::<1, 1>(),
        Err(Error::Key { offset: 4, error: ShortError::Utf8(error) }) if error.valid_up_to() == 1
    ));
}

#[test]
fn limits_nested() {
    let data = [0, 0, 0, 0, 0, 0, 0, 6, 0, 11, 0, 0, 0, 0];
    let mut records = Records::<_, 0, Span<Domain>>::new(data.as_slice());
    let mut scan = records.scan();
    assert_eq!(scan.try_table::<1, 0>(), Ok(()));
    assert_eq!(scan.try_table::<1, 0>(), Err(Error::Nodes));
    assert_eq!(scan.try_table::<1, 1>(), Err(Error::Depth));
    assert_eq!(scan.offset(), 4);
    assert!(records.table().expect("present").is_empty());
}
