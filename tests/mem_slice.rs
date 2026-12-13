use o3::buffer::write::consume::Error;

#[test]
fn splits_while() {
    let values = [0, 1, 2, 3];
    let mut storage = values;
    for source in [&values[..], &values[..0]] {
        let mut bytes = &mut storage[..source.len()];
        let base = bytes.as_ptr();
        let short = source.len() + 1;
        assert_eq!(
            Error::take_mut(&mut bytes, short).err(),
            Error::check(short, source.len()).err()
        );
        for limit in 0..=source.len() {
            let mut calls = 0;
            let end = bytes
                .iter()
                .take_while(|&&value| {
                    calls += 1;
                    value < limit
                })
                .count();
            let mut tail = &mut *bytes;
            let left = Error::take_mut(&mut tail, end).expect("prefix");
            assert_eq!(calls, (limit + 1).min(source.len()));
            assert_eq!(left, &source[..limit]);
            assert_eq!(tail, &source[limit..]);
            assert_eq!(left.as_ptr(), base);
            assert_eq!(tail.as_ptr(), base.wrapping_add(limit));
        }
    }
}
