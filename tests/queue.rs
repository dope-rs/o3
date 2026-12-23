use o3::data;
use std::{collections, rc};

fn step<const N: usize>(
    real: &mut data::queue::Queue<rc::Rc<u32>, N>,
    want: &mut collections::VecDeque<rc::Rc<u32>>,
    item: Option<rc::Rc<u32>>,
) {
    match item {
        Some(item) => match real.room() {
            Some(mut room) => {
                assert_eq!(room.back(), want.back_mut());
                assert_eq!(room.push(item.clone()), &mut item.clone());
                want.push_back(item);
                assert!(want.len() <= N);
            }
            None => assert_eq!(want.len(), N),
        },
        None => assert_eq!(real.pop_front(), want.pop_front()),
    }
    assert_eq!((real.len(), real.is_empty()), (want.len(), want.is_empty()));
    assert_eq!(real.back(), want.back());
    assert_eq!(real.back_mut(), want.back_mut());
    assert!(real.iter().eq(want.iter()));
    for index in 0..=2 * N {
        assert_eq!(real.get(index), want.get(index));
        assert_eq!(real.get_mut(index), want.get_mut(index));
    }
}

fn ways<const N: usize>() {
    for path in 0..1_u32 << 12 {
        let mut real = data::queue::Queue::<_, N>::BLANK;
        let mut want = collections::VecDeque::new();
        for turn in 0..12 {
            let item = (path >> turn & 1 == 0).then(|| rc::Rc::new(turn));
            step(&mut real, &mut want, item);
        }
    }
}

#[test]
fn sizes() {
    ways::<1>();
    ways::<2>();
    ways::<4>();
}

#[test]
fn drops() {
    let item = rc::Rc::new(());
    let mut queue = data::queue::Queue::<_, 8>::BLANK;
    while let Some(room) = queue.room() {
        room.push(item.clone());
    }
    assert_eq!(rc::Rc::strong_count(&item), 9);
    drop(queue.pop_front());
    assert_eq!(rc::Rc::strong_count(&item), 8);
    drop(queue);
    assert_eq!(rc::Rc::strong_count(&item), 1);
}
