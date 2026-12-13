use o3::depot::{
    Bounds,
    arena::linked::fifo::{Conflict, Residents},
};

#[test]
fn queues_once() {
    let queue = Residents::try_new(3).expect("rows");
    let first = (7, 1);
    let second = (8, 2);
    let other = (10, 5);
    assert!(matches!(
        queue.try_register((0, first), (3, second)),
        Err(Conflict::Bounds(Bounds {
            index: 3,
            capacity: 3
        }))
    ));
    assert!(matches!(
        queue.try_register((0, first), (0, second)),
        Err(Conflict::Alias(0))
    ));
    assert!(queue.iter().all(|owner| owner.is_none()));
    let old = queue.try_register((0, (7, 3)), (1, second)).expect("pair");
    let pair = queue.try_register((0, first), (2, other)).expect("replace");
    assert_eq!(pair.try_push::<false>(first), Ok(true));
    assert_eq!(old.try_push::<false>((7, 3)), Err((7, 3)));
    assert_eq!(old.try_push::<true>(second), Ok(true));
    assert_eq!(old.try_push::<true>(second), Ok(false));
    for (index, (a, b)) in [((0, other), (2, first)), ((2, first), (1, other))]
        .into_iter()
        .enumerate()
    {
        assert!(matches!(
            queue.try_register(a, b),
            Err(Conflict::Linked(held)) if held == index
        ));
    }
    assert_eq!(queue.iter().last(), Some(Some(other)));

    let moved = queue;
    assert_eq!(moved.pop_front(), Some(first));
    let new = (9, 4);
    let pair = moved.try_register((0, new), (2, other)).expect("reuse");
    assert_eq!(pair.try_push::<false>(new), Ok(true));
    assert_eq!(moved.pop_front(), Some(second));
    assert_eq!(moved.pop_front(), Some(new));
    assert!(moved.pop_front().is_none());
    assert!(moved.iter().eq([Some(new), Some(second), Some(other)]));
}
