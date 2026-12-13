pub mod common;

use common::buffer::domain::Capacity;
use o3::buffer::{
    bytes::bounded::Text,
    resident::AllocError,
    storage::text::packed::{Records, ShortError, Sparse},
};

#[test]
fn retains_sparse_fields() {
    let input = [0xff, 0, 2, 0xc3, 0xa9, 1, 0];
    let mut records = Records::<_, 3>::new(input.as_slice());
    let mut scan = records.scan();
    assert_eq!(scan.take::<1>(), Some(&[0xff]));
    assert_eq!(scan.try_short::<2>(), Ok(""));
    assert_eq!(scan.try_short::<0>(), Ok("é"));
    assert_eq!(scan.try_short::<0>(), Err(ShortError::Nul(6)));
    assert_eq!((scan.offset(), scan.remaining()), (5, 2));
    let expected = [Some("é"), None, Some("")];
    assert_eq!([0, 1, 2].map(|i| records.get(i)), expected);

    Capacity(input.len()).scope(|budget| {
        let budget = budget.any();
        let hold = budget.try_charge(1).expect("hold one");
        let full = Records::<_, 3>::new(input.as_slice());
        let Err(AllocError::Budget(error)) = full.try_copy(budget) else {
            panic!("budget")
        };
        assert_eq!(error.into_parts().1, input.len() - 1);
        drop(hold);
        let copy = records.try_copy(budget).expect("retain");
        assert_eq!([0, 1, 2].map(|i| copy.get(i)), expected);
        assert_eq!(copy.as_slice(), input);
        assert_eq!(budget.resident(), input.len());
        drop(copy);
        assert_eq!(budget.resident(), 0);
    });

    let mut draft = Sparse::<2>::default();
    let [empty, a, b, tail, scalar, water] =
        ["", "a", "b", "later", "水", "water"].map(|s| Text::try_str(s).expect("short"));
    for value in [empty, empty, a, b] {
        draft.try_set::<0, 512>(value).expect("set");
    }
    draft.try_set::<1, 512>(tail).expect("add");
    draft.try_set::<0, 512>(scalar).expect("edit");
    draft.try_set::<1, 512>(water).expect("replace moved field");
    let frozen = draft.freeze(Some(3));
    let ptr = frozen.as_slice().as_ptr();
    let kept = frozen.try_clone().expect("clone");
    drop(frozen);
    assert_eq!(kept.as_slice().as_ptr(), ptr);
    assert_eq!(kept.as_slice(), b"\x05water\x03\xe6\xb0\xb4");
    assert_eq!([0, 1].map(|i| kept.get(i)), [Some("水"), Some("water")]);
    assert_eq!(kept.extra(), Some(&3));
}
