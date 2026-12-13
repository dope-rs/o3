pub mod common;

use common::depot::map::{Query, Select as _};
use o3::depot::map::{
    Entry, Plan,
    keyed::{Ranked, linked, pool::Owner as _},
};

#[test]
fn retains_physical_entry() -> Result<(), &'static str> {
    let mut map = linked::Table::<Ranked<u64, u64, u64>, Box<[_]>>::try_new(Plan::fixed::<3>())
        .expect("three residents");
    let mut selected = None;
    for key in 1..=3 {
        let entry = map
            .entry(Query::collision(key))
            .expect("room")
            .vacant()
            .ok_or("fresh slot")?;
        if key == 3 {
            selected = Some(entry.slot());
        }
        entry.insert((key, key * 10));
    }
    assert_eq!(
        map.occupied(Query::collision(1))
            .map(|e| e.into_inner().into_parts().2),
        Some(10)
    );
    let index = selected.expect("physical identity");
    let mut entry = map.held(index).ok_or("live")?;
    assert_eq!(entry.slot(), index);
    assert_eq!(*entry.get().key(), 3);
    entry.set(0);
    *entry.get_mut().value_mut() = 31;
    let entry = map.peek_mut().expect("new minimum");
    assert_eq!(entry.slot(), index);
    assert_eq!(entry.into_inner().into_parts().2, 31);
    assert!(
        matches!(map.entry(Query::collision(4)),Ok(Entry::Vacant(entry)) if entry.slot()==index)
    );
    for (key, slot) in [(4, index.get()), (5, 1)] {
        let entry = map
            .entry(Query::collision(key))
            .expect("room")
            .vacant()
            .ok_or("recycled slot")?;
        assert_eq!(entry.slot().get(), slot);
        entry.insert((2, key * 10));
    }
    for key in [5, 2, 4] {
        assert_eq!(
            map.peek_mut().map(|e| e.into_inner().into_parts()),
            Some((key, 2, key * 10))
        );
    }
    assert_eq!(map.pool().len(), 0);
    Ok(())
}
