pub mod common;

use std::{cell::Cell, hint, mem, ptr};

use common::{Counted, Order, alloc::system::Tracker, depot::CompactBytes};
use o3::{
    alloc::array::raw::Fill,
    depot::{
        Bounds,
        array::{self, Len, copy, sorted},
    },
    mem::slot,
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn copy_shape() {
    let original = copy::Vec::from([3_u64, 5, 11, 13]);
    let copied = original;
    assert_eq!(&*copied, [3, 5, 11, 13]);
    assert!(original.extent().vacancy().is_none());
    assert!(copy::Vec::<u64, 0>::new().is_empty());
    assert!(copy::Vec::from([(), ()]).extent().vacancy().is_none());
    assert!(!mem::needs_drop::<copy::Vec<u64, 4>>());
    assert!(!mem::needs_drop::<copy::IntoIter<u64, 4>>());
    assert_eq!(
        mem::size_of::<copy::Vec<u64, 4>>(),
        mem::size_of::<[u64; 4]>() + mem::size_of::<usize>()
    );
    assert_eq!(
        mem::size_of::<copy::Vec<u8, 65>>(),
        mem::size_of::<CompactBytes>()
    );
}

#[test]
fn length_overflow() {
    for actual in [3, usize::MAX] {
        assert_eq!(
            Len::<2>::try_from(actual),
            Err(Bounds {
                index: actual,
                capacity: 2
            })
        );
    }
    let len = Len::<2>::try_from(2).expect("boundary length");
    assert_eq!(len.prefix(&[1, 2]), &[1, 2]);
}

#[test]
fn pinned_prefix() {
    use std::{marker::PhantomPinned, pin::pin};

    use common::depot::arena::slab::external::Pinned;

    let drops = [const { Cell::new(0) }; 4];
    {
        let mut items = pin!(drops.each_ref().map(Pinned::new));
        for item in items.iter() {
            item.address.set(ptr::from_ref(item));
        }
        let (first, second) = {
            let mut prefix = Len::exact::<3>().pins(items.as_mut());
            let first = prefix.next().expect("first");
            let second = prefix.next().expect("second");
            assert_eq!(prefix.len(), 1);
            (first, second)
        };
        assert!(ptr::eq(first.as_ref().get_ref(), first.address.get()));
        let address = second.address.get();
        assert!(ptr::eq(second.as_ref().get_ref(), address));
        let again = array::Vacancy::at::<1>().pin_mut(items.as_mut());
        assert!(ptr::eq(again.as_ref().get_ref(), address));
    }
    assert_eq!(drops.map(Cell::into_inner), [1; 4]);

    let items = pin!([PhantomPinned; 2]);
    let mut pair = Len::MAX.pins(items);
    let first = pair.next().expect("first");
    let second = pair.next().expect("second");
    assert!(ptr::eq(first.as_ref().get_ref(), second.as_ref().get_ref()));
}

#[test]
fn copy_mutation_bounds() {
    let mut values = copy::Vec::<_, 4>::new();
    values.vacancy().expect("first position").insert(3);
    assert_eq!(
        values
            .try_concat(Some(&copy::Vec::from([5, 7, 9, 11])))
            .err(),
        Some(Bounds {
            index: 5,
            capacity: 4
        })
    );
    values = values
        .try_concat(Some(&copy::Vec::from_one(5)))
        .expect("two positions");
    values.vacancy().expect("third position").insert(7);
    assert_eq!(&*values, [3, 5, 7]);
    values.vacancy().expect("last position").insert(9);
    assert!(values.extent().vacancy().is_none());
    assert!(values.vacancy().is_none());
    assert_eq!(&*values, [3, 5, 7, 9]);

    values[1] = 6;
    assert_eq!(values.pop(), Some(9));
    assert_eq!(&*values, [3, 6, 7]);
    for expected in [Some(7), Some(6), Some(3), None] {
        assert_eq!(values.pop(), expected);
    }
    assert!(copy::Vec::<u8, 0>::new().vacancy().is_none());
    assert_eq!(copy::Vec::<u8, 0>::new().pop(), None);
}

#[test]
fn sorted_membership() {
    Tracker::assert_idle(|| {
        let mut values = sorted::Set::<_, 4>::new();
        for value in [5, 1, 9, 3] {
            values.try_insert(value).expect("unique member");
        }
        assert_eq!(
            values.try_insert(7),
            Err(sorted::Error::Full {
                value: 7,
                capacity: 4
            })
        );
        for value in [1, 3, 5, 9] {
            assert_eq!(
                values.try_insert(value),
                Err(sorted::Error::Duplicate {
                    value,
                    existing: value
                })
            );
        }
        assert_eq!(
            sorted::Set::<_, 0>::new().try_insert(1),
            Err(sorted::Error::Full {
                value: 1,
                capacity: 0
            })
        );
    });
    assert_eq!(
        mem::size_of::<sorted::Set<u64, 4>>(),
        mem::size_of::<copy::Vec<u64, 4>>()
    );
}

#[test]
fn retains_original_slots() {
    let mut values = hint::black_box(copy::Vec::from([[2_u64; 6], [7; 6], [4; 6], [5; 6]]));
    let base = values.as_ptr();
    let kept = [[2; 6], [4; 6]];
    let before = Tracker::begin();
    for (all, expected) in [(None, &kept[..]), (Some(true), &kept), (Some(false), &[])] {
        let count = values.len();
        let mut sift = values.sift();
        for index in 0..count {
            let row = sift.row().expect("original row");
            let value = row.get();
            assert_eq!(ptr::from_ref(value), base.wrapping_add(index));
            if all.unwrap_or(value[0] % 2 == 0) {
                row.keep();
            }
        }
        assert!(sift.row().is_none());
        drop(sift);
        assert_eq!(&*values, expected);
    }
    before.finish().assert_idle();
    assert!(values.sift().row().is_none());
    assert!(values.is_empty());
}

#[test]
fn mapping_retains_source() {
    let source = copy::Vec::from([3, 5, 8, 13]);
    let mut mapped = copy::Vec::<_, 4>::new();
    Tracker::assert_idle(|| {
        let mut fill = mapped.map_from(&source);
        while let Some(((slot, value), out)) = fill.row() {
            out.insert((slot.commit(), value));
        }
    });
    for (index, (len, value)) in mapped.iter().enumerate() {
        assert_eq!(len.get(), index + 1);
        assert!(ptr::eq(*value, &source[index]));
    }
}

#[test]
fn mapping_releases_values() {
    let counts = [const { Cell::new(Some(0)) }; 2];
    let source = copy::Vec::from([0, 1]);
    {
        let mut mapped = array::Vec::from(counts.each_ref().map(Counted));
        assert_eq!(mapped.len(), 2);
        let mut fill = mapped.map_from(&source);
        while let Some((index, out)) = fill.row() {
            out.insert(Counted(&counts[*index]));
        }
        assert_eq!(counts.each_ref().map(Cell::get), [Some(1); 2]);
    }
    assert_eq!(counts.each_ref().map(Cell::get), [Some(2); 2]);
    let mut empty = array::Vec::<u8, 0>::new();
    let source = copy::Vec::<u8, 0>::new();
    assert!(empty.map_from(&source).row().is_none());
    assert!(empty.is_empty());
}

#[test]
fn default_is_empty() {
    let count = Cell::new(Some(0));
    Tracker::assert_idle(|| {
        let mut values = array::Vec::<Counted<_>, 2>::default();
        assert!(values.is_empty());
        values
            .vacancy()
            .expect("empty vector")
            .insert(Counted(&count));
        let owned = mem::take(&mut values);
        assert!(values.is_empty());
        assert_eq!(owned.len(), 1);
        assert_eq!(count.get(), Some(0));
        drop(owned);
        assert_eq!(count.get(), Some(1));
        assert!(array::Vec::<Counted<&Cell<Option<usize>>>, 0>::default().is_empty());
    });
}

#[test]
fn len_proofs() {
    assert_eq!(Len::<4>::ZERO.get(), 0);
    assert_eq!(Len::<4>::ONE.get(), 1);
    assert_eq!(Len::<4>::MAX.get(), 4);
    assert_eq!(Len::<4>::exact::<3>().get(), 3);
    let mut values = [0; 256];
    let slot = array::Vacancy::<256>::at::<255>();
    *slot.get_mut(&mut values) = 7;
    assert_eq!(values[255], 7);
    assert_eq!(slot.commit().get(), 256);
    let last = array::Vacancy::<{ u32::MAX as usize }>::at::<{ u32::MAX as usize - 1 }>();
    assert_eq!(last.commit().get(), u32::MAX as usize);
    assert_eq!(mem::size_of::<array::Vacant<'_, u64, 4>>(), 16);
    assert_eq!(
        mem::size_of::<Option<array::Vacant<'_, u64, 4>>>(),
        mem::size_of::<array::Vacant<'_, u64, 4>>()
    );
}

#[test]
fn front_restores_owner() {
    let counts = [const { Cell::new(Some(0)) }; 2];
    let mut values = array::Vec::<_, 2>::new();
    let mut fill = values.fill(Len::MAX);
    while let Some((slot, out)) = fill.row() {
        out.insert((slot.index(), Counted(&counts[slot.index()])));
    }
    let mut values = values.into_iter();
    let removed = values.remove_front().expect("front");
    assert_eq!(removed.sink().index(), 0);
    drop(removed);
    assert_eq!(values.remaining().get(), 2);
    let (slot, value) = values.remove_front().expect("restored front").into_parts();
    assert_eq!((slot.index(), value.0), (0, 0));
    drop(values);
    let mut source = array::Vec::from([value]).into_iter();
    let borrowed = &mut source;
    let value = borrowed.next().expect("borrowed retained item");
    assert!(borrowed.next().is_none());
    assert_eq!(borrowed.remaining().get(), 0);
    assert!(source.next().is_none());
    drop(source);
    assert_eq!(counts.each_ref().map(Cell::get), [0, 1].map(Some));
    drop(value);
    assert_eq!(counts.each_ref().map(Cell::get), [Some(1); 2]);
}

#[test]
fn guard_release_order() {
    let order = Cell::new(Some(0));
    let mut backing = mem::MaybeUninit::uninit();
    assert!(matches!(
        Order::fill(Fill::new(slot::Vacant::new(&mut backing)), &order, true),
        Err(3)
    ));
    assert_eq!(order.get(), Some(12));
    order.set(Some(0));
    {
        let values = Order::fill(Fill::new(slot::Vacant::new(&mut backing)), &order, false)
            .expect("complete array");
        assert_eq!(values.each_ref().map(|value| value.1), [1, 2, 3]);
        assert_eq!(order.get(), Some(0));
    }
    assert_eq!(order.get(), Some(123));
}

#[test]
fn guard_large_zst() {
    const N: usize = u32::MAX as usize + 1;
    let mut backing = mem::MaybeUninit::<[(); N]>::uninit();
    let vacant = Fill::new(slot::Vacant::new(&mut backing))
        .next()
        .continue_value()
        .expect("nonempty backing array");
    assert!(vacant.insert(()).next().is_continue());
}

#[test]
fn lifecycle_no_alloc() {
    Tracker::assert_idle(|| {
        let mut owned = array::Vec::<u64, 4>::new();
        let mut fill = owned.fill(Len::exact::<2>());
        while let Some((slot, out)) = fill.row() {
            out.insert(slot.index() as u64 + 1);
        }
        assert_eq!(owned.push(3), Ok(()));
        let mut iter = owned.into_iter();
        assert_eq!(iter.next(), Some(1));
        assert!(iter.eq([2, 3]));

        let copied = copy::Vec::from([3_u64, 5]);
        assert_eq!(copied.into_iter().sum::<u64>(), 8);

        let mut backing = mem::MaybeUninit::<[(); 0]>::uninit();
        let empty = Fill::new(slot::Vacant::new(&mut backing))
            .next()
            .break_value()
            .expect("zero capacity is full");
        assert_eq!(empty.into_inner(), []);
    });
}
