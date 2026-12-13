pub mod common;

use common::depot::map::Map;
use o3::{
    depot::map::{
        self,
        ledger::{
            Active, Capacity, Direct, Draft, Error, Plan, Position, Session, Staged, Store,
            WriteError,
        },
    },
    mem::Rejected,
};

#[test]
fn circular_records() {
    let plan = Plan::<Map<Direct>>::try_new(102).expect("plan");
    let mut table = plan.try_allocate(102, ()).expect("table");
    let mut store = Store::try_new(map::Plan::fixed::<3>(), 70).expect("store");
    let a: [&[u8]; 2] = [b"x", b"1"];
    let b: [&[u8]; 2] = [b"x", b"2"];
    let mut draft = Draft::new(&mut table, &mut store);
    for field in [a, b, a] {
        draft
            .try_append(field, Some(0), 1)
            .expect("append")
            .commit(0);
    }
    assert_eq!(draft.staged([b"x"], 0, 0), Some(0));
    assert_eq!(draft.staged([b"x"], 0, 1), Some(1));
    draft.finish().apply();

    let mut draft = Draft::new(&mut table, &mut store);
    let oldest = Position::Base(2);
    assert_eq!(
        draft.try_admit(b, [0, 1], oldest).err(),
        Some(Error::Eviction(oldest))
    );
    assert_eq!(draft.base(a, 1, 1), Some(2));
    draft.try_append(b, None, 1).expect("exact only").commit(0);
    draft.finish().apply();

    let mut draft = Draft::new(&mut table, &mut store);
    assert_eq!(draft.base([b"x"], 0, 0), Some(1));
    assert_eq!(draft.base(b, 1, 0), Some(0));
    assert_eq!(draft.base(a, 1, 2), None);
    let full = [7; 69];
    draft
        .try_append([b"k", &full], None, 1)
        .expect("full")
        .commit(17);
    draft.finish().apply();
    let record = table.get(0).expect("full turn").parts();
    assert_eq!(record.suffix.0, full);
    assert_eq!(record.flags, 17);
    assert!(table.get((u32::MAX as usize).saturating_add(1)).is_none());

    let empty = Plan::<Map<Staged>>::try_new(0)
        .expect("empty plan")
        .try_allocate(0, ())
        .expect("empty");
    assert_eq!(
        Active::try_begin(empty).err().map(Rejected::discard),
        Some(Capacity {
            required: 32,
            limit: 0
        })
    );
    let plan = Plan::<Map<Staged>>::try_new(40).expect("plan");
    let mut table = plan.try_allocate(40, ()).expect("staged");
    let mut active = Active::try_begin(&mut table)
        .map_err(Rejected::discard)
        .expect("begin");
    active.writer().try_write([b"xy", b"z"]).expect("prefix");
    active.seal_prefix().expect("split");
    let mut writer = active.writer();
    writer.try_write([b"ab"]).expect("partial");
    writer.rollback();
    assert_eq!(active.pending(), (b"xyz".as_slice(), b"".as_slice()));
    let mut writer = active.writer();
    assert_eq!(
        writer.try_write([b"01", b"2345"]),
        Err(WriteError::Capacity {
            required: 41,
            limit: 40
        })
    );
    writer.try_write([b"01", b"23"]).expect("suffix");
    active.commit(9);
    table.duplicate(0).expect("advance");
    table.duplicate(0).expect("wrap");
    let wrapped = table.get(0).expect("wrapped").parts();
    assert_eq!(wrapped.prefix, (b"xy".as_slice(), b"z".as_slice()));
    assert_eq!(wrapped.suffix.0, b"0123");

    let mut session = Session::new(table, ());
    let (_, idle) = session.view().err().expect("idle");
    let mut active = idle.try_begin().expect("begin");
    assert_eq!(active.copy_prefix(0), Ok(9));
    active.resume(1);
    let (phase, window) = session.writing().expect("active");
    *phase += 1;
    window.writer().try_write([b"!"]).expect("resume");
    let (phase, active) = session.view().ok().expect("resumed");
    assert_eq!(phase, 2);
    active.publish(11, ());
    let copy = session.table().get(0).expect("copy").parts();
    assert_eq!(copy.prefix.0, b"xyz");
    assert_eq!(copy.suffix.0, b"!");
    assert_eq!(copy.flags, 11);
}
