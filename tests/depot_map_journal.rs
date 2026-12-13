pub mod common;

use common::depot::map::{Query, Row, Select};
use o3::depot::map::{
    Plan,
    keyed::{Full, JournalPlan},
};

#[test]
fn publishes_prefixes() {
    let plan = JournalPlan::<_, u32, Row<u32>>::try_new(Plan::fixed::<2>(), 4).expect("plan");
    let mut book = plan.try_allocate(7).expect("journal");
    assert_eq!(book.limits(), (2, 4));
    let key = Query::new(7, 1);
    let mut first = book.try_append([b"a", b"bc"]).expect("first");
    let (prior, cells) = first.parts_mut();
    assert_eq!(prior.iter().len(), 0);
    let [mut names, _] = cells.split();
    names.entry(key).vacant().expect("name").insert(1);
    first.commit(9);
    assert_eq!(book.cell::<1>().get(key).expect("tip").value, 1);
    assert_eq!(
        book.try_append([b"", b"de"]).err(),
        Some(Full::Bytes {
            required: 5,
            limit: 4
        })
    );
    book.try_append([b"", b"x"]).expect("abandon");
    assert_eq!(book.len(), 1);
    let mut next = book.try_append([b"d", b""]).expect("exact");
    assert_eq!(next.ordinal(), 1);
    let (prior, cells) = next.parts_mut();
    let line = prior.iter().next().expect("previous");
    assert_eq!(line.slices::<1>(), [b"a"]);
    assert_eq!(line.slices::<2>(), [b"a".as_slice(), b"bc"]);
    let [_, mut exact] = cells.split();
    exact
        .entry(key)
        .vacant()
        .expect("tip")
        .insert(*line.payload());
    next.commit(2);
    assert_eq!(
        book.try_append([b"e", b""]).err(),
        Some(Full::Entries { len: 2, limit: 2 })
    );
    let last = book.lines().iter().next_back().expect("last");
    assert_eq!(last.bytes(), 1);
    assert_eq!(last.slices::<2>(), [b"d".as_slice(), b""]);
    {
        let (rows, mut tips) = book.drain();
        assert!(rows.copied().eq([9, 2]));
        for (mut cells, value) in tips.split().into_iter().zip([1, 9]) {
            assert_eq!(cells.remove(key).expect("unlist").value, value);
        }
    }
    assert!(book.is_empty());
    assert!(book.cell::<1>().get(key).is_none());
    book.try_append([b"", b"1234"]).expect("reuse").commit(3);
    let reused = book.lines().iter().next().expect("reused");
    assert_eq!(reused.slices::<2>(), [b"".as_slice(), b"1234"]);
    book.try_append([b"", b""]).expect("empty").commit(4);
    assert_eq!(book.lines().iter().nth(1).expect("empty").bytes(), 0);
}
