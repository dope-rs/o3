use o3::{
    base::num::bounded,
    depot::{
        Bounds,
        array::Index,
        queue::{
            indexed::{fifo, lanes},
            links,
            tagged::entry,
        },
    },
};

#[test]
fn retains_count() {
    let count = bounded::raw::U32::<1, 0xff_ffff>::exact::<2>();
    let mut rows = lanes::Fixed::<_, _, 2>::try_new(count).expect("lanes");
    let lane = Index::at::<1>();
    let last = links::Index::try_new(1).expect("last");
    let index = links::Index::try_new(2).expect("outside");
    rows.try_vacant(last, lane).expect("free").push_back(7);
    assert_eq!(
        rows.try_vacant(index, lane).err(),
        Some(entry::Error::Index(Bounds {
            index,
            capacity: count,
        }))
    );
    let head = rows.front(lane).ok().expect("queued");
    assert_eq!(head.into_payload().into_inner(), 7);

    let key = bounded::raw::U32::<0, 0xff_ffff>::exact::<1>();
    let mut rearm = fifo::List::try_count(count).expect("rearm");
    rearm.try_entry(key).expect("last").schedule::<true>(());
    let (selected, ()) = rearm.pop().expect("scheduled");
    assert_eq!(*selected.key(), key);
}
