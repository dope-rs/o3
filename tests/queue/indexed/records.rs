use o3::depot::{
    Bounds, capacity,
    queue::{
        indexed::{lanes::runtime, planes::groups},
        links, tagged,
    },
};

#[test]
fn replaces_bucket_records() {
    let rows = capacity::Limit::<2>::fixed::<2>();
    let shape = tagged::Domain::bounded(
        groups::Rows::<_, 2>::new(rows),
        groups::Buckets::<_, 4>::new(rows),
    );
    let mut table = runtime::Fifo::<u8, _, _, links::raw::List>::try_new(shape).expect("table");
    let [first, last, outside] = [0, 1, 2].map(|i| links::Index::try_new(i).expect("row"));
    for (row, values) in [(first, [(0, &11), (8, &12)]), (last, [(0, &21), (1, &22)])] {
        table.try_replace(row, values.map(Some)).expect("pair");
    }
    assert!(
        table
            .bucket(8)
            .eq([(last, &21), (first, &12), (first, &11)])
    );
    table
        .try_replace(first, [Some((8, &13)), Some((1, &14))])
        .expect("replace");
    assert_eq!(
        table.try_replace(outside, [None; 2]),
        Err(Bounds {
            index: outside,
            capacity: 2
        })
    );
    assert!(table.bucket(0).eq([(first, &13), (last, &21)]));
    assert!(table.bucket(1).eq([(first, &14), (last, &22)]));
    table.try_replace(first, [None; 2]).expect("clear");
    assert!(table.bucket(0).eq([(last, &21)]));
    assert!(table.bucket(1).eq([(last, &22)]));
}
