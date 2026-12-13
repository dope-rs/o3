use o3::buffer::{
    raw::Scatter as _,
    segments::scatter::{Member, Parts, PartsCursor, Tail, Take},
    storage::{self, inline},
};

#[test]
fn scatter_stream_pair() {
    let bytes = b"abcdef";
    for split in 0..=bytes.len() {
        let (prefix, body) = bytes.split_at(split);
        let (tail, _) = Tail::try_new(storage::Shared::from(body)).expect("bounded");
        let pair = storage::Shared::pair(&tail, prefix, 0).expect("pair");
        assert!(pair.seek(bytes.len() + 1).is_none());
        for start in 0..=bytes.len() {
            for cap in 1..=bytes.len() + 1 {
                let pair = storage::Shared::pair(&tail, prefix, 0).expect("pair");
                let mut cursor = pair.seek(start).expect("valid offset");
                let mut limited = cursor.take_bytes(cap);
                let held = [limited.next(), limited.next()];
                let end = bytes.len().min(start + cap);
                assert_eq!(cursor.remaining(), bytes.len() - end);
                let rest = cursor.take_bytes(usize::MAX);
                assert!(rest.flat_map(|part| part.bytes()).eq(&bytes[end..]));
                let selected = held.into_iter().flatten().flat_map(|part| part.bytes());
                assert!(selected.eq(&bytes[start..end]));
            }
        }
    }
}

#[test]
fn scatter_stream_parts() {
    let bytes = b"xyzabcde";
    for start in [0, 3] {
        let prefix = inline::Bytes::<3>::from_slice(&bytes[start..3]).expect("prefix");
        let owner = storage::Shared::try_copy(b"abc").expect("body");
        let ptr = owner.as_ref().as_ptr();
        let body = storage::NonEmpty::try_new(owner.into()).expect("body");
        let parts = Parts::new(prefix, body, *b"de");
        let expected = &bytes[start..];
        for offset in 0..=expected.len() {
            for cap in 1..=expected.len() + 1 {
                let mut cursor = parts.cursor(offset).expect("valid offset");
                for head in expected[offset..].chunks(cap) {
                    let chunks = Take::<_, 2>::new(&mut cursor, cap);
                    assert!(chunks.flat_map(|part| part.bytes()).eq(head));
                }
                assert_eq!(cursor.remaining(), 0);
            }
        }
        assert!(parts.cursor(expected.len() + 1).is_none());
        let mut cursor = parts.cursor(3 - start).expect("body offset");
        let mut chunks = cursor.take_bytes(5);
        let held = chunks.next().expect("body");
        assert_eq!(chunks.next().expect("suffix").bytes(), b"de");
        assert_eq!(held.bytes().as_ptr(), ptr);
    }
    let mut end = PartsCursor::<3, 2>::single(b"abcde");
    assert_eq!(end.take_bytes(3).next().expect("head").bytes(), b"abc");
    assert_eq!(end.take_bytes(3).next().expect("tail").bytes(), b"de");
}

#[test]
fn retains_array_prefix() {
    use o3::{base::num::bounded::raw::NonZeroU32, buffer::raw::Chunk};

    let input = *b"abcd";
    for n in 1..=4 {
        let len = NonZeroU32::<1, 4>::new(n).expect("length");
        let part = Chunk::<8>::prefix(&input, len);
        let mut out = [0; 8];
        part.copy_to(&mut out);
        assert_eq!(part.bytes().as_ptr(), input.as_ptr());
        assert_eq!(part.len32::<8>().get(), n);
        let (prefix, tail) = out.split_at(len.into_usize());
        assert_eq!(prefix, &input[..len.into_usize()]);
        assert!(tail.iter().all(|b| *b == 0));
    }
}
