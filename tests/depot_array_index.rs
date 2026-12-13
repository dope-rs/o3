use std::{array::from_fn, convert::identity, mem, num, pin::Pin};

use o3::depot::{
    Bounds,
    array::{self, bits},
};

#[test]
fn retains_wide_positions() {
    let indices = array::Vacancy::<256>::build(|slot| array::Index::from(&slot));
    let mut values = from_fn(identity);
    for (offset, index) in indices.into_iter().enumerate() {
        assert_eq!(array::Index::try_from(offset), Ok(index));
        let encoded = num::NonZero::<u16>::from(index);
        assert_eq!(usize::from(encoded.get()), offset + 1);
        let slot = array::Vacancy::from(index);
        assert_eq!(slot.index(), offset);
        assert_eq!(*slot.pin_mut(Pin::new(&mut values)), offset);
    }
    let last = array::Index::from(&array::Vacancy::<65535>::at::<65534>());
    assert_eq!(array::Vacancy::from(last).commit().get(), 65535);
    assert_eq!(array::Index::try_from(65534usize), Ok(last));
    assert_eq!(
        array::Index::<65535, num::NonZero<u16>>::try_from(65535usize),
        Err(Bounds {
            index: 65535,
            capacity: 65535
        })
    );
}

#[test]
fn selects_last_bit() {
    let last = array::Index::from(&array::Vacancy::<16>::at::<15>());
    let mut set = bits::Set::<_, 16>::EMPTY;
    set.insert(last);
    assert_eq!(set.pop_first(), Some(last));
    assert!(set.is_empty());
}

#[test]
fn retains_fixed_domain() {
    assert_eq!(mem::size_of::<array::Index<255>>(), 1);
    assert_eq!(mem::size_of::<Option<array::Index<255>>>(), 1);
    assert!(array::Index::<255>::new(255).is_none());
    assert!(array::Index::<0>::new(0).is_none());
    assert!(array::Index::<4>::new(usize::MAX).is_none());
    for value in 0..=u8::MAX {
        assert_eq!(
            array::Index::<4>::mask(value).index(),
            usize::from(value & 3)
        );
    }
    assert_eq!(array::Index::<0>::iter().count(), 0);
    for (offset, index) in array::Index::<255>::iter().rev().enumerate() {
        let expected = 254 - offset;
        assert_eq!(array::Index::new(expected), Some(index));
        assert_eq!(index.index(), expected);
        assert_eq!(index.widen::<255>().index(), expected);
        assert_eq!(index.into_u32::<254>().into_usize(), expected);
    }
    let values = [0, 2, 4];
    let keys = values.map(|v| [v]);
    for end in array::Index::<4>::iter() {
        let mut target = mem::MaybeUninit::uninit();
        let added = end.insert(&values, 9, &mut target);
        assert_eq!(added[end.index()], 9);
        assert!(added.iter().copied().filter(|&value| value != 9).eq(values));
        assert_eq!(end.next::<5>().index(), end.index() + 1);
        assert_eq!(
            end.previous::<3>().map(|index| index.index()),
            end.index().checked_sub(1)
        );
        for limit in 0_i32..=6 {
            let gap = end.upper(&keys, [limit - 1].as_slice());
            assert_eq!(
                gap.index(),
                values[..end.index()].partition_point(|value| *value < limit)
            );
        }
    }
    assert_eq!(array::Index::<254>::at::<253>().next::<255>().index(), 254);
    assert_eq!(
        array::Index::<1>::at::<0>().insert(&[], 9_u8, &mut mem::MaybeUninit::uninit()),
        &[9]
    );
    let first = array::Index::from(array::Vacancy::<1>::at::<0>());
    assert_eq!(*first.get(&[7]), 7);
    let mut compact = [0; 255];
    let last = array::Index::from(array::Vacancy::<255>::at::<254>());
    *last.get_mut(&mut compact) = 11;
    assert_eq!(compact[254], 11);
}
