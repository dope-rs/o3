use std::num::NonZero;

use o3::{
    base::num::bounded,
    depot::{
        self,
        arena::slab,
        map::{self, keyed::exact},
        queue::links,
    },
};

#[test]
fn retains_packed_key() {
    type Key = slab::raw::Packed<NonZero<u32>, ()>;
    let high = NonZero::<u32>::MAX;
    let low = NonZero::<u32>::MIN;
    let last = Key::new((), high, bounded::raw::U32::from_one(high));
    assert_eq!(depot::raw::Key::into_raw(last), u64::MAX - 1);
    assert_eq!(links::Index::from(last).position(), high);

    let position = bounded::raw::U32::from_one(low);
    let stored = Key::new((), high, position);
    let key = Key::new((), low, position);
    let mut table = exact::Table::<Key, u8>::try_new(map::Plan::fixed::<1>()).expect("table");
    let Ok(map::Entry::Vacant(row)) = table.entry(stored) else {
        unreachable!("vacant")
    };
    row.insert(7);
    assert_eq!(
        table.entry(key).err(),
        Some(exact::Refusal::Held { key, stored })
    );
    let row = table.scan(0..1).expect("live");
    assert_eq!(
        (row.key().id(), row.key().position(), row.into_inner()),
        (high, position, 7)
    );
}
