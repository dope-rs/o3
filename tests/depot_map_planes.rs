pub mod common;

use common::depot::map::{Query, Row, Select};
use o3::depot::map::{
    Plan,
    keyed::{PlaneError, PlanePlan},
};

#[test]
fn populated_planes() {
    type Book = PlanePlan<u8, u64, Option<Row<u32>>>;
    let rows = Plan::fixed::<3>();
    let index = 16 * size_of::<Option<Row<u32>>>();
    let start = index + 3 * size_of::<u64>();
    assert_eq!(
        Book::try_new(rows, 5, start + 4).err(),
        Some(PlaneError::DataEnd { start, len: 5 })
    );
    let plan = Book::try_new(rows, 5, start + 5).expect("exact capacity");
    assert_eq!(plan.index_bytes(), index);
    assert_eq!(plan.tail_bytes(), start + 5);
    assert_eq!(plan.layout().size(), plan.size());
    let mut book = plan.try_allocate(1).expect("book");
    let (head, records, mut index, bytes) = book.parts_mut();
    *head += 1;
    records[2] = 17;
    bytes[0] = 9;
    let [mut names, mut exacts] = index.split();
    let key = Query::new(7, 0);
    let next = Query::new(7, 1);
    for (query, value) in [(key, 3), (next, 5)] {
        names.entry(query).vacant().expect("name").insert(value);
    }
    exacts.entry(key).vacant().expect("exact").insert(7);
    let view = book.view();
    assert_eq!(view.cell::<1>().get(key).expect("name").value, 3);
    assert_eq!(view.cell::<2>().get(key).expect("exact").value, 7);
    let (_, _, mut index, _) = book.parts_mut();
    assert_eq!(index.split()[0].remove(key).expect("remove").value, 3);
    assert_eq!(index.split()[0].get(next).expect("collision").value, 5);
    let view = book.view();
    assert!(view.cell::<1>().get(key).is_none());
    assert_eq!(view.cell::<2>().get(key).expect("exact").value, 7);
    assert_eq!(*view.header(), 2);
    assert_eq!(view.parts().0, &[0, 0, 17]);
    assert_eq!(view.parts().1, &[9, 0, 0, 0, 0]);

    let empty = PlanePlan::<(), u64, ()>::try_new(Plan::fixed::<0>(), 0, 0).expect("empty plan");
    let mut empty = empty.try_allocate(()).expect("empty book");
    let (_, records, _, bytes) = empty.parts_mut();
    assert!(records.is_empty() && bytes.is_empty());
}
