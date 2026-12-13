use o3::depot::array::Staging;
use std::mem::MaybeUninit;

#[test]
fn merges_staged_rows() {
    let mut rows = [MaybeUninit::<[usize; 3]>::uninit(); 6];
    {
        let (mut spans, mut gaps) = Staging::<u32, 6>::pair::<u16, _, _>(&mut rows);
        for item in [1, 3, 4, 6] {
            spans.try_push(item, 6).expect("seed");
        }
        gaps.try_push(5, 1).expect("part");
        assert_eq!(gaps.try_push(2, 1), Err(2));
        assert!(spans.try_merge(3).is_none());
        let mut merge = spans.try_merge(2).expect("room");
        assert_eq!(merge.insert(5, 8), Err(8));
        merge.insert(3, u32::from(gaps[0])).expect("last");
        assert_eq!(merge.before(), &[1, 3, 4]);
        merge.insert(1, 2).expect("first");
        assert_eq!(merge.insert(0, 0), Err(0));
        assert_eq!(&*spans, &[1, 2, 3, 4, 5, 6]);
        spans.advance(2);
        assert_eq!(&*spans, &[3, 4, 5, 6]);
        spans.try_merge(2).expect("room").insert(2, 7).expect("one");
        assert_eq!(&*spans, &[3, 4]);
        gaps.clear();
        assert!(gaps.is_empty());
    }
    let (left, right) = Staging::<u16, 6>::pair::<u32, _, _>(&mut rows);
    assert!(left.is_empty() && right.is_empty());
}
