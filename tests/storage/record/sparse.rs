use o3::buffer::storage::range::sparse::{Shadow, Store};
use std::mem::MaybeUninit;

#[test]
fn merges_sparse_spans() {
    let mut slots = [MaybeUninit::uninit(); 2];
    let mut bytes = Store::<12, 2>::try_new(100).expect("storage");
    let mut plan = Shadow::new(100, &mut slots);
    let right = plan.stage(106, 2).expect("right");
    assert!(bytes.apply(right, b"g").is_err());
    assert!(bytes.front().is_none());
    bytes.apply(right, b"gh").expect("right");
    let left = plan.stage(102, 2).expect("left");
    assert!(plan.stage(110, 1).is_err());
    for (start, len, at) in [
        (100, 2, 106),
        (110, 2, 106),
        (100, 2, 100),
        (110, 2, 110),
        (106, 6, 108),
    ] {
        let mut other = Shadow::new(100, &mut slots);
        other.stage(start, len).expect("unrelated span");
        let edit = other.stage(at, 2).expect("detached edit");
        assert!(bytes.apply(edit, b"XYij").is_err());
    }
    assert_eq!(bytes.front(), Some(b"gh".as_slice()));
    bytes.apply(left, b"cd").expect("left");

    let mut plan = bytes.shadow(&mut slots);
    assert_eq!(plan.front_len(100), Ok(None));
    let bridge = plan.stage(103, 4).expect("bridge");
    assert_eq!(plan.front_len(102), Ok(Some(6)));
    assert_eq!(bytes.front(), Some(b"cd".as_slice()));
    bytes.apply(bridge, b"XefY").expect("merged");
    assert_eq!(bytes.front(), Some(b"cdefgh".as_slice()));
    assert!(bytes.apply(bridge, b"XefY").is_err());
    bytes.consume(108);
    assert!(bytes.front().is_none());

    let mut plan = bytes.shadow(&mut slots);
    assert!(plan.stage(107, 1).is_err());
    assert!(plan.stage(120, 1).is_err());
    let near = plan.stage(117, 1).expect("near");
    let far = plan.stage(119, 1).expect("far");
    bytes.apply(near, b"a").expect("near");
    bytes.apply(far, b"z").expect("far");
    assert!(bytes.apply(bridge, b"XefY").is_err());
    assert_eq!(bytes.front(), Some(b"a".as_slice()));
    bytes.consume(118);
    assert_eq!(bytes.front(), Some(b"z".as_slice()));
}
