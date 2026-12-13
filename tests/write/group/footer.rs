use std::num::NonZero;

use o3::{
    base::num::bounded,
    buffer::{
        Residency as _,
        write::{self, Sink as _},
    },
};

#[test]
fn retains_footer() {
    type Entry = (NonZero<u32>, u32, NonZero<u64>);
    let first: Entry = (NonZero::<u32>::MIN, 7, NonZero::<u64>::MIN);
    let second = (first.0.saturating_add(1), 9, first.2.saturating_add(3));
    let mut bytes = Vec::new();
    let wire = bounded::raw::U32::exact::<7>();
    let mut batch = write::raw::Batch::try_footer(&mut bytes, wire, 2).expect("room");
    for (entry, packet) in [(first, b"abc".as_slice()), (second, b"de")] {
        batch.reserve(u16::MAX);
        let mut spare = batch.spare();
        spare.write_slice(packet).expect("packet");
        write::Commit::commit(spare);
        batch.try_publish().expect("nonempty");
        batch.try_record(entry).expect("participant");
    }
    assert_eq!(batch.try_record(first), Err(first));
    assert_eq!(batch.reserve(u16::MAX), 2);
    let mut spare = batch.spare();
    spare.write_slice(b"xx").expect("discarded");
    write::Commit::commit(spare);
    let mut payload = batch.finish().into_inner();
    assert_eq!(payload.as_ref(), b"abcde");
    assert_eq!(payload.resident(), 7 + 1 + 2 * size_of::<Entry>());
    payload.as_mut().fill(0);
    assert!(payload.records().eq([first, second]));

    let mut bytes = payload.into_inner();
    let pointer = bytes.as_ptr();
    let empty = write::raw::Batch::<write::raw::Entries<Entry>>::try_footer(&mut bytes, wire, 2)
        .expect("reused")
        .finish()
        .into_inner();
    assert_eq!(empty.as_ref(), b"");
    assert_eq!(empty.records().len(), 0);
    let recycled = empty.into_inner();
    assert_eq!(recycled.as_ptr(), pointer);
}
