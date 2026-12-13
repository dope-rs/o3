use std::ptr;

use o3::depot::array::{self, Index, copy};

#[test]
fn cycles_prefix() {
    type Cycle = array::raw::Cycle<u8, Index<128>, 128>;
    let mut values = copy::Vec::new();
    assert!(Cycle::new(&values).is_none());
    for value in 0..128 {
        values.vacancy().expect("slot").insert(value);
        if matches!(value, 0 | 2 | 127) {
            let cycle = Cycle::new(&values).expect("nonempty");
            assert_eq!(cycle.entries().len(), values.len());
            let first = cycle.first();
            let mut selected = first;
            for (index, row) in cycle.entries().iter().enumerate() {
                assert!(ptr::eq(selected.row(), row));
                assert_eq!(row.index.index(), index);
                assert_eq!(usize::from(row.value), index);
                selected = selected.advance();
            }
            assert!(ptr::eq(selected.row(), first.row()));
        }
    }
}
