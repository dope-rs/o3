pub mod common;

use std::{cell::Cell, mem};

use common::{Counted, Order, alloc::system::Tracker, depot::Fault};
use o3::{
    alloc::{Global, array::raw::Fill},
    base::cell::region,
    depot::array::{self, IntoIter, Len, init},
    mem::slot,
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn guard_restores_prefix() {
    let counts = [const { Cell::new(Some(0)) }; 3];
    let mut values = counts.each_ref().map(|count| Some(Counted(count)));
    let mut backing = mem::MaybeUninit::uninit();
    let mut guard = Fill::new(slot::Vacant::<[_; 3]>::new(&mut backing));
    for input in &mut values[..2] {
        let vacant = guard.next().continue_value().expect("remaining position");
        let value = input.take().expect("owned value");
        guard = vacant.insert(value);
    }
    assert!(values[0].is_none() && values[1].is_none());
    for (value, slot) in array::Drain::from(guard).zip(&mut values) {
        *slot = Some(value);
    }
    assert!(values.iter().all(Option::is_some));
    assert_eq!(counts.each_ref().map(Cell::get), [Some(0); 3]);
    drop(values);
    assert_eq!(counts.each_ref().map(Cell::get), [Some(1); 3]);
}

#[test]
fn guard_drains_prefix() {
    let order = Cell::new(Some(0));
    let mut backing = mem::MaybeUninit::uninit();
    let mut guard = Fill::new(slot::Vacant::<[_; 4]>::new(&mut backing));
    for value in 1..=3 {
        guard = guard
            .next()
            .continue_value()
            .expect("remaining position")
            .insert(Order(&order, value));
    }
    let mut values = array::Drain::from(guard);
    let first = values.next().expect("initialized prefix");
    assert_eq!((first.1, values.len()), (1, 2));
    values.as_mut_slice()[0].1 = 4;
    drop(values);
    assert_eq!(order.get(), Some(43));
    drop(first);
    assert_eq!(order.get(), Some(431));
}

#[test]
fn prefix_reuses_backing() {
    let orders = [const { Cell::new(Some(0)) }; 2];
    let mut backing = Global
        .try_fixed::<Order<'static>, 3>()
        .expect("reusable prefix backing");
    let pointer = backing.as_ptr().cast::<()>();
    let cases = [(Err(Fault::Element(2)), 13), (Ok(3), 134)];
    for (order, (expected, drops)) in orders.iter().zip(cases) {
        let before = Tracker::begin();
        let result = region::Seed::scope(&mut *backing, |seed, backing| {
            let prefix = &mut init::Prefix::<Order<'_>, 3>::new(backing, seed);
            assert!(prefix.as_slice().is_empty());
            let [first, second] =
                [1, 2].map(|digit| prefix.vacancy().expect("row").insert(Order(order, digit)));
            assert_eq!(prefix.get(first).1, 1);
            prefix.get_mut(second).1 = 3;
            assert_eq!(prefix.as_slice().as_ptr().cast::<()>(), pointer);
            if expected.is_err() {
                return Err(Fault::Element(2));
            }
            prefix.vacancy().expect("last").insert(Order(order, 4));
            assert!(prefix.vacancy().is_none());
            Ok(prefix.as_slice().len())
        });
        before.finish().assert_idle();
        assert_eq!(result, expected);
        assert_eq!(order.get(), Some(drops));
    }
    drop(backing);
    assert_eq!(orders.each_ref().map(Cell::get), [Some(13), Some(134)]);
}

#[test]
fn scoped_prefix_capacity() {
    let mut empty: [mem::MaybeUninit<u8>; 0] = [];
    region::Seed::scope(&mut empty, |seed, empty| {
        let prefix = &mut init::Prefix::<u8, 0>::new(empty, seed);
        assert!(prefix.vacancy().is_none());
        assert!(prefix.as_slice().is_empty());
    });
    let mut backing = [mem::MaybeUninit::<u8>::uninit(); 256];
    region::Seed::scope(&mut backing, |seed, backing| {
        let prefix = &mut init::Prefix::<u8, 256>::new(backing, seed);
        assert!(prefix.vacancy().is_some());
        for value in u8::MIN..=u8::MAX {
            let key = prefix.vacancy().expect("bounded position").insert(value);
            assert_eq!(*key.as_inner(), value);
            assert_eq!(*prefix.get(key), value);
        }
        assert!(prefix.vacancy().is_none());
        assert_eq!(prefix.as_slice().len(), 256);
    });
}

#[test]
fn mapped_prefix_reuses() {
    let mut input = [const { mem::MaybeUninit::<Cell<Option<usize>>>::uninit() }; 4];
    let mut backing = Global
        .try_fixed::<[usize; 2], 4>()
        .expect("reusable mapping backing");
    let pointer = backing.as_ptr().cast::<()>();
    let before = Tracker::begin();
    region::Seed::scope(&mut input, |seed, input| {
        let mut source = init::Prefix::<_, 4>::new(input, seed);
        for _ in 0..4 {
            source.vacancy().expect("source").insert(Cell::new(Some(0)));
        }
        let counts = source.as_slice();
        for partial in [true, false] {
            let mut guard = init::Rows::new(&mut backing, &source);
            for index in 0..4 {
                let row = guard.row().expect("source row");
                if partial && index == 1 {
                    continue;
                }
                if partial && index == 3 {
                    break;
                }
                let value = Counted(row.source());
                row.insert(value);
            }
            if partial {
                let mut values = guard.into_iter();
                let mapped = values.as_slice();
                assert_eq!(mapped.as_ptr().cast::<()>(), pointer);
                assert_eq!(mapped.len(), 2);
                assert!(std::ptr::eq(mapped[1].0, &counts[2]));
                assert!(counts.iter().map(Cell::get).eq([Some(0); 4]));
                let first = values.next().expect("first mapped value");
                drop(values);
                assert!(counts.iter().map(Cell::get).eq([0, 0, 1, 0].map(Some)));
                drop(first);
            } else {
                assert!(guard.row().is_none());
            }
        }
        assert!(counts.iter().map(Cell::get).eq([2, 1, 2, 1].map(Some)));
    });
    before.finish().assert_idle();
}

#[test]
fn iter_range_and_drop() {
    assert_eq!(
        mem::size_of::<array::Vec<u64, 4>>(),
        5 * mem::size_of::<usize>()
    );
    assert_eq!(
        mem::size_of::<IntoIter<u64, 4>>(),
        mem::size_of::<array::Vec<u64, 4>>()
    );

    let counts = [const { Cell::new(Some(0)) }; 4];
    let mut values = array::Vec::<_, 4>::new();
    let mut fill = values.fill(Len::MAX);
    while let Some((slot, out)) = fill.row() {
        out.insert(Counted(&counts[slot.index()]));
    }
    let mut values = values.into_iter();
    assert!(values.next().is_some());
    assert_eq!(values.count(), 3);
    assert_eq!(counts.each_ref().map(Cell::get), [Some(1); 4]);

    let mut values = array::Vec::from(counts.each_ref().map(Counted));
    {
        let mut drained = values.drain();
        drop(drained.next().expect("first value"));
    }
    assert_eq!(counts.each_ref().map(Cell::get), [Some(2); 4]);
    assert_eq!(values.extent().get(), 0);
    values
        .vacancy()
        .expect("drained position")
        .insert(Counted(&counts[0]));
    drop(values);
    assert_eq!(counts.each_ref().map(Cell::get), [3, 2, 2, 2].map(Some));
}
