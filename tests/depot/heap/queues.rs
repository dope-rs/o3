use o3::depot::{
    array,
    capacity::Limit,
    heap::{self, keyed},
    queue::links::Index,
};

#[test]
fn keeps_events_on_clear() -> Result<(), heap::Error<Limit<4>>> {
    let mut rows = keyed::Queues::<_, Index, 4>::try_new(Limit::fixed::<4>(), 7)?;
    let data = array::Index::<2>::at::<0>();
    let control = array::Index::<2>::at::<1>();
    let [first, middle, last, prior, outside] =
        [0, 1, 2, 3, 4].map(|i| Index::try_new(i).expect("index"));
    assert!(rows.select(outside).is_none());
    for key in [first, middle, last] {
        rows.occupied(key).expect("scheduled").remove();
        rows.select(key).expect("resident").move_to_back(data);
    }
    rows.select(prior).expect("prior").move_to_back(control);
    let mut retry = rows.vacant(middle).expect("vacant");
    retry.move_to_back(control);
    retry.insert(2);
    assert_eq!(rows.first(), Some((middle, 2)));
    assert_eq!(rows.clear(), 2);
    assert_eq!(rows.first(), None);
    let (key, value) = rows.pop_front(control).expect("first control");
    assert_eq!((key, *value), (prior, prior));
    *value = middle;
    rows.select(key).expect("retained").move_to_back(data);
    for (lane, index, saved) in [
        (control, middle, middle),
        (data, first, first),
        (data, last, last),
        (data, prior, middle),
    ] {
        let (key, value) = rows.pop_front(lane).expect("queued");
        assert_eq!((key, *value), (index, saved));
    }
    assert!(rows.is_empty(data) && rows.is_empty(control));
    Ok(())
}
