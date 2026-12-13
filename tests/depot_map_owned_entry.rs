pub mod common;

use common::depot::map::{Aligned, Query, Select as _};
use o3::depot::{
    capacity::Full,
    map::{
        Plan,
        keyed::{Ranked, linked},
    },
};

#[test]
fn retains_owned_key() {
    let mut map = linked::Table::<Ranked<Aligned, u32, u32>, Box<[_]>>::try_new(Plan::fixed::<1>())
        .expect("map");
    let key = Query::collision(Aligned(17));
    map.entry(key)
        .expect("space")
        .vacant()
        .expect("vacant")
        .insert((3, 5));
    assert_eq!(map.occupied(key).map(|entry| *entry.get().value()), Some(5));
    let key = Box::new(Aligned(23));
    let (key, cause) = map
        .entry(Query::collision(*key))
        .map_err(|cause| (key, cause))
        .err()
        .expect("full");
    assert_eq!(key.0, 23);
    assert_eq!(cause, Full);
    assert!(map.occupied(Query::collision(*key)).is_none());
    assert_eq!(
        map.peek().map(|node| (node.key().0, *node.value())),
        Some((17, 5))
    );
}
