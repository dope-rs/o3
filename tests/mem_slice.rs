use o3::mem::slice::Ext as _;

#[test]
fn splits_while() {
    let source = [0, 1, 2, 3];
    for limit in 0..=source.len() {
        let mut calls = 0;
        let (left, right) = source.split_while(|&value| {
            calls += 1;
            value < limit
        });
        assert_eq!(calls, (limit + 1).min(source.len()));
        assert_eq!(left, &source[..limit]);
        assert_eq!(right, &source[limit..]);
        assert_eq!(left.as_ptr(), source.as_ptr());
        assert_eq!(right.as_ptr(), source[limit..].as_ptr());
    }
    let mut called = false;
    let (left, right) = source[..0].split_while(|_| {
        called = true;
        false
    });
    assert!(!called && left.is_empty() && right.is_empty());
}
