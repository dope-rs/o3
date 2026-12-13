pub mod common;

use std::{cell::Cell, mem::size_of, num::NonZero, ptr};

use common::Counted;
use o3::{
    base::{cell::region, num::bounded::raw::NonZeroU32},
    depot::queue::indexed::fifo::forward::{Row, Store},
};

#[test]
fn defers_front() {
    type Header = [u64; 5];
    type Data = [Cell<i32>; 7];
    const {
        assert!(size_of::<Store<Header, Data>>() == 24);
        assert!(size_of::<Row<Header, Data>>() == 72);
    }
    let mut queue = Store::<Header, Data>::try_new(NonZero::new(2).expect("two")).expect("rows");
    assert_eq!(queue.capacity(), 2);
    assert!(queue.entry(2).is_none());
    assert!(queue.front().is_none());
    let entry = queue.entry(1).expect("last");
    entry.aux()[1].set(19);
    let data = entry.aux().as_ptr();
    entry.mark();
    for index in [0, 1, 0] {
        queue.entry(index).expect("admitted").mark();
    }
    assert_eq!(queue.front().expect("deferred").index(), 1);
    let first = queue.front().expect("retry").pop().into_row();
    assert_eq!(first.aux()[1].get(), 19);
    assert_eq!(queue.front().expect("second").pop().index(), 0);
    assert!(queue.is_empty());
    let storage = queue.into_storage();
    assert!(ptr::eq(storage[1].aux().as_ptr(), data));
}

#[test]
fn requeues_member() {
    region::Seed::scope(&mut (), |seed, ()| {
        let (seed, other) = seed.split();
        let capacity = NonZeroU32::<1, 2>::exact::<2>();
        let dropped = Cell::new(Some(0));
        let partial = Store::try_fill(capacity, other).expect("rows");
        let place = partial.next().continue_value().expect("first");
        drop(place.insert(Counted(&dropped), ()));
        assert_eq!(dropped.get(), Some(1));

        let mut fill = Store::try_fill(capacity, seed).expect("rows");
        for _ in 0..capacity.into_usize() {
            let place = fill.next().continue_value().expect("vacant");
            let slot = place.position().into_usize() + 4;
            fill = place.insert(String::from("udp"), slot);
        }
        let mut queue = fill.next().break_value().expect("full");
        let first = queue.first();
        let key = first.key();
        first.mark();
        queue.entry(1).expect("installed").mark();
        let mut member = queue.front().expect("first").pop();
        assert_eq!(*member.aux(), 5);
        member.get_mut().push('1');
        member.push();
        let second = queue.front().expect("second").pop();
        assert_eq!(second.key().position().get(), 2);
        assert_eq!(*second.aux(), 6);
        assert_eq!(queue.front().expect("requeued").pop().get(), "udp1");
        assert!(queue.front().is_none());
        for member in queue.iter_mut() {
            member.push('!');
        }
        assert_eq!(queue.resolve(key), "udp1!");
        assert!(queue.iter().map(String::as_str).eq(["udp1!", "udp!"]));
    });
}
