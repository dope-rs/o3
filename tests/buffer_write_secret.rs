use o3::buffer::{pool, write::raw::Secret};
use o3::depot::capacity;

#[test]
fn secret_packet() {
    let slot = Secret::<8, 4>::default();
    let pool = pool::Pool::try_from(pool::Width::<16>::new(1).expect("layout")).expect("pool");
    assert_eq!(slot.prefix::<4>(), None);
    slot.try_install(b"namecode").expect("vacant");
    assert_eq!(slot.try_install(b"rejected"), Err(capacity::Full));
    assert_eq!(slot.prefix(), Some(*b"name"));
    let head = b"header01";
    let saved = slot.copy(&pool, head).expect("packet");
    assert!(slot.copy(&pool, head).is_none());
    slot.clear();
    assert_eq!(slot.prefix::<4>(), None);
    assert_eq!(saved.as_slice(), b"header01namecode");
    drop(saved);
    let blank = slot.copy(&pool, head).expect("reused");
    assert_eq!(blank.as_slice(), b"header01name\0\0\0\0");
    slot.try_install(b"nextdata").expect("vacant");
    assert_eq!(slot.prefix(), Some(*b"next"));
}
