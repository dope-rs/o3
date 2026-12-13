use o3::buffer::{
    pool::{
        self,
        packed::{Error, Fault, Grow, LEN, Records},
    },
    raw::Freeze as _,
    write::Sink as _,
};

#[test]
fn records() {
    let lease = pool::Span::try_new(40).expect("slot");
    let start = lease.as_ref().as_ptr();
    let mut block = Records::<_, 2>::try_new(lease).expect("prefix");
    block
        .try_append([b"x", b"y"], [b"1", b"2"], true)
        .expect("fragments")
        .commit();
    let refused = block.try_append([b"ab", b"c"], [b"de", &[0; 12]], false);
    let Some(Error::Write(error)) = refused.err() else {
        unreachable!("capacity")
    };
    let (need, room) = error.into_parts();
    assert_eq!((need.get(), room), (26, 25));
    let empty = block.try_field().expect("draft");
    assert_eq!(empty.finish(1, false), Err(Error::Layout([0, 1, 0])));
    {
        let mut draft = block.try_field().expect("draft");
        draft.write_slice(b"cancel").expect("capacity");
    }
    let mut draft = block.try_field().expect("last");
    draft.write_slice(b"z").expect("name");
    draft.finish(1, false).expect("empty value");
    let block = block.freeze().retain();
    assert_eq!(start, block.as_ref().as_ptr());
    assert_eq!(block.get(b"z"), Some(b"".as_slice()));
    let admitted = Records::<_, 2>::try_from(block.as_ref()).expect("records");
    let mut records = admitted.iter();
    let first = records.next().expect("first");
    assert_eq!(
        (first.name, first.value),
        (b"xy".as_slice(), b"12".as_slice())
    );
    assert!(first.flag && !first.tag);
    assert_eq!(records.count(), 1);

    let mut fields = Records::new();
    let mut value = fields.try_entry(b"k", 2, false).expect("stage");
    value.write_byte(0xff).expect("partial");
    assert_eq!(
        value.commit(),
        Err(Grow::ValueLengthMismatch {
            expected: 2,
            actual: 1,
        })
    );
    assert!(fields.as_ref().is_empty());
    let mut value = fields.try_entry(b"k", 1, false).expect("next");
    value.write_byte(0xff).expect("complete");
    value.commit().expect("publish");
    let mut bytes = fields.into_inner();
    bytes[LEN - 1] = 2;
    assert_eq!(
        Records::<_>::try_from(bytes),
        Err(Fault::Flag {
            offset: 0,
            value: 2
        })
    );
}
