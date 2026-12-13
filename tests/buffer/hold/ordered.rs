use std::ptr;

use o3::buffer::hold::{self, ranges};

#[test]
fn selects_ordered_chunks() {
    let bytes = b".abc.de".as_slice();
    let mut runs = hold::raw::Ordered::default();
    runs.try_reserve(2).expect("reserve");
    for span in [1..2, 2..4, 5..7] {
        runs.try_push(span).expect("append");
    }
    for span in [6..8, 7..7, 7..usize::MAX] {
        assert!(matches!(
            runs.try_push(span.clone()),
            Err(hold::raw::OrderError::Range { start, end }) if (start..end) == span
        ));
    }
    assert_eq!((runs.count(), runs.bytes()), (2, 5));
    let short = &bytes[..6];
    let (owner, error) = runs.try_set(short).err().expect("short").into_parts();
    assert!(ptr::eq(owner, short));
    assert_eq!(
        error,
        ranges::Error::Bounds {
            index: 1,
            start: 5,
            end: 7,
            len: 6,
        }
    );
    {
        let set = runs.try_set(bytes).expect("bind");
        let mut chunks = set.chunks();
        assert_eq!((set.len(), chunks.len()), (5, 2));
        for part in [&bytes[1..4], &bytes[5..]] {
            let chunk = chunks.next().expect("chunk");
            assert!(ptr::eq(chunk.as_ref(), part));
        }
    }
    runs.clear();
    assert!(runs.try_set(&bytes[..0]).expect("empty").is_empty());
}
