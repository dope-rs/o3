use std::mem::MaybeUninit;

use o3::depot::array::{Index, Sparse};

#[test]
fn sparse_first_span() {
    let mut slots = [MaybeUninit::uninit(); 32];
    let last = Index::at::<31>();
    let mut seen = Sparse::new(&mut slots);
    assert_eq!(seen.insert(last, (1, 12)), None);
    assert_eq!(seen.insert(Index::at::<0>(), (19, 30)), None);
    assert_eq!(seen.bits(), 0x8000_0001);
    assert_eq!(seen.insert(last, (34, 40)), Some((1, 12)));
    assert_eq!(seen.insert(last, (48, 59)), Some((1, 12)));

    let mut next = Sparse::new(&mut slots);
    assert_eq!(next.bits(), 0);
    assert_eq!(next.insert(last, (74, 83)), None);
    assert_eq!(next.insert(last, (97, 99)), Some((74, 83)));
}
