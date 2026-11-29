pub mod common;

#[test]
fn retains_physical_entry() {
    use common::depot::map::Collision;
    use o3::depot::{map::priority, raw::Proof};

    let plan = priority::Plan::new(3).expect("three residents fit");
    let mut map = priority::Min::try_new(plan, Collision).expect("priority map allocates");
    let mut selected = None;
    for key in 1..=3_u64 {
        let entry = map.try_entry(key).expect("resident capacity");
        assert!(matches!(&entry, priority::Entry::Vacant(_)));
        if let priority::Entry::Vacant(entry) = entry {
            if key == 3 {
                selected = Some(entry.index());
            }
            entry.insert(key, key * 10);
        }
    }
    assert_eq!(map.remove(&1), Some(10));
    let index = selected.expect("selected physical identity");
    // SAFETY: this exact map still owns the selected resident; only another node retired.
    let mut entry: priority::Occupied<'_, _, _, _> =
        unsafe { Proof::new((&mut map, index)) }.into();
    assert_eq!(entry.index(), index);
    assert_eq!(*entry.key(), 3);
    entry.set(0);
    *entry.get_mut() = 31;
    let entry = map.peek_mut().expect("new minimum");
    assert_eq!(entry.index(), index);
    assert_eq!(entry.remove(), 31);
    assert_eq!(map.pop(), Some((2, 2, 20)));
    assert!(map.is_empty());
}
