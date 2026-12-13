use std::{mem::size_of, num::NonZero};

use o3::base::{
    marker::ThreadBound,
    num::{
        Epoch, Generation, Step,
        bounded::{self, Error, NonZeroUsize, Overflow, U64, Usize},
    },
};

use bounded::raw::{NonZeroU32, U32};

#[test]
fn u32_bounds() {
    assert_eq!(
        [0, 1, 65_535, 65_536].map(|n| U32::<1, 65_535>::new(n).map(U32::get)),
        [None, Some(1), Some(65_535), None]
    );
    let max = u32::MAX as usize;
    assert_eq!(
        [max, max + 1].map(|n| U32::<0, { u32::MAX }>::from_usize(n).map(U32::get)),
        [Some(u32::MAX), None]
    );
    assert_eq!([1, 2].map(U32::<2, 1>::new), [None; 2]);
    assert_eq!(size_of::<U32<1, 31>>(), size_of::<u32>());
}

#[test]
fn nonzero_bounds() {
    type Length = NonZeroU32<3, 7>;
    type Count = NonZeroUsize<3, 7>;
    const MIN: Length = Length::exact::<3>();
    assert_eq!(Length::new(3), Some(MIN));
    for n in [0, 2, 3, 7, 8] {
        let expected = (3..=7).contains(&n).then_some(n);
        assert_eq!(Length::new(n as u32).map(Length::into_usize), expected);
        assert_eq!(Count::new(n).map(Count::get), expected);
    }
    let min = Count::new(3).expect("inclusive lower bound");
    assert_eq!(min.into_count().get(), 3);
    let max = Length::from_usize(7).expect("inclusive upper bound");
    assert_eq!(max.nonzero().get(), 7);
    assert_eq!(max.into_u32().get(), 7);
    assert_eq!(max.into_usize(), 7);
    assert!(NonZeroU32::<1, { u32::MAX }>::from_usize(usize::MAX).is_none());
}

#[test]
fn retains_positive_extent() {
    type Length = NonZeroU32<1, 65_535>;
    assert_eq!(U32::<0, 0>::exact::<0>().nonzero(), None);
    let end = U32::<0, 65_535>::exact::<65_535>().nonzero();
    assert_eq!(size_of::<Option<Length>>(), size_of::<u32>());
    let full = Length::from_u16(NonZero::<u16>::MAX);
    assert_eq!(end, Some(full));
    assert_eq!(full.extend::<0, 70_000>().get(), 65_535);
    assert_eq!(full.extend::<100, 65_635>().get(), 65_635);
    let one = Length::try_usize(NonZero::<usize>::MIN).expect("one");
    assert_eq!(one.get(), 1);
    assert_eq!(
        Length::try_usize(NonZero::<usize>::MAX).map_err(Overflow::actual),
        Err(usize::MAX)
    );
}

#[test]
fn count_preserves_bounds() {
    let one = NonZeroUsize::<1, 1>::new(1).expect("single capacity");
    assert_eq!(one.into_count().get(), 1);
    let max = NonZeroUsize::<1, { usize::MAX }>::new(usize::MAX).expect("full capacity");
    assert_eq!(max.into_count().get(), usize::MAX);
    assert_eq!(Usize::<0>::ZERO.get(), 0);
    assert_eq!(
        [0, 7, 8].map(Usize::<7>::new),
        [Some(Usize::ZERO), Some(Usize::MAX), None]
    );
    let limit = Usize::<7>::new(3).expect("prefix limit");
    for value in [0, 2, 3, usize::MAX] {
        let short = U32::<0, 7>::prefix(value, U32::exact::<7>());
        assert_eq!(short.into_usize(), value.min(7));
        assert_eq!(Usize::prefix(value, limit).get(), value.min(3));
    }
    assert_eq!(U32::<0, 7>::prefix(usize::MAX, U32::exact::<0>()).get(), 0);
    let one = Usize::<1>::ZERO.try_add(1).expect("single capacity");
    assert_eq!(one.get(), 1);
    let full = Usize::<{ usize::MAX }>::ZERO
        .try_add(usize::MAX)
        .expect("full capacity");
    assert_eq!(full.get(), usize::MAX);
    assert_eq!(
        full.try_add(1),
        Err(Error {
            value: usize::MAX,
            incoming: NonZero::<usize>::MIN,
            maximum: usize::MAX,
        })
    );
}

#[test]
fn one_based_retains_bounds() {
    assert_eq!(
        [NonZero::<u32>::MIN, NonZero::<u32>::MAX].map(|n| U32::from_one(n).into_usize()),
        [0, u32::MAX as usize - 1]
    );
    const ZERO: U32<0, 0> = NonZeroU32::<1, 1>::exact::<1>().into_index();
    const LAST: U32<0, { u32::MAX - 1 }> =
        NonZeroU32::<1, { u32::MAX }>::exact::<{ u32::MAX }>().into_index();
    assert_eq!((ZERO.get(), LAST.get()), (0, u32::MAX - 1));
    assert_eq!(ZERO.position::<1>().get(), 1);
    assert_eq!(LAST.position::<{ u32::MAX }>().get(), u32::MAX);
    let field = U32::<0, 0b1010>::mask(0b1100);
    let position = field.position::<11>();
    assert_eq!(position.get(), 9);
    assert_eq!(position.into_index(), field);
    assert_eq!(NonZeroU32::<3, 7>::exact::<3>().into_index::<6>().get(), 2);
}

#[test]
fn u32_exact_overflow() {
    const ZERO: Result<U32<0, 0>, Overflow<0>> = U32::try_usize(0);
    assert_eq!(ZERO.expect("zero belongs to the zero domain").get(), 0);
    assert_eq!(U32::<0, 0>::try_usize(1).map_err(Overflow::actual), Err(1));
    assert_eq!(
        [7, 8, usize::MAX].map(|n| U32::<0, 7>::try_usize(n)
            .map(U32::get)
            .map_err(Overflow::actual)),
        [Ok(7), Err(8), Err(usize::MAX)]
    );
    assert_eq!(
        [u32::MAX as usize, usize::MAX].map(|n| U32::<0, { u32::MAX }>::try_usize(n)
            .map(U32::get)
            .map_err(Overflow::actual)),
        [Ok(u32::MAX), Err(usize::MAX)]
    );
}

#[test]
fn u32_clamps() {
    assert_eq!([2, 5, 8].map(|n| U32::<3, 7>::clamp(n).get()), [3, 5, 7]);
    assert_eq!(U32::<3, 7>::new(5).map(U32::into_usize), Some(5));
}

#[test]
fn u32_derived_bounds() {
    const LOW: U32<3, 7> = U32::exact::<3>();
    const HIGH: U32<3, 7> = U32::exact::<7>();
    const WIDE: [U32<0, 9>; 2] = [LOW.widen(), HIGH.widen()];
    const SAME: U32<3, 7> = HIGH.widen();
    assert_eq!(WIDE.map(U32::get), [3, 7]);
    assert_eq!(SAME.get(), 7);
    const DIFFERENCE: U32<0, 7> = LOW.abs_diff(HIGH);
    let gaps = [DIFFERENCE, HIGH.abs_diff(LOW), LOW.abs_diff(LOW)];
    assert_eq!(gaps.map(U32::get), [4, 4, 0]);
    assert_eq!(
        U32::<0, { u32::MAX }>::exact::<0>()
            .abs_diff(U32::exact::<{ u32::MAX }>())
            .get(),
        u32::MAX
    );
}

#[test]
fn u64_keeps_domain_layout() {
    const MAX: u64 = (1 << 62) - 1;
    type Count = U64<0, MAX>;
    assert_eq!(Count::clamp(u64::MAX).get(), MAX);
    assert_eq!(U64::<3, 7>::clamp(2).get(), 3);
    assert_eq!(
        [0, MAX, MAX + 1].map(|n| Count::new(n).map(Count::get)),
        [Some(0), Some(MAX), None]
    );
    assert_eq!(Count::from_usize(63).map(Count::get), Some(63));
    assert!((U64::<2, 1>::new(1)).is_none());
    assert_eq!(size_of::<Count>(), size_of::<u64>());
}

#[test]
fn u64_subtraction_bounds() {
    const BOUND: U64<0, 7> = U64::mask(7);
    const BEFORE: Option<U64<0, 7>> = BOUND.checked_sub(1);
    assert_eq!(BEFORE.map(U64::get), Some(6));
    assert_eq!(
        [0, 7, 8].map(|value| BOUND.checked_sub(value).map(U64::get)),
        [Some(7), Some(0), None]
    );
    assert_eq!(
        [0, 0b1100, u64::MAX].map(|value| U64::<0, 0b1010>::mask(value).get()),
        [0, 0b1000, 0b1010]
    );
    let full = U64::<0, { u64::MAX }>::mask(u64::MAX);
    assert_eq!(U64::<0, 0>::mask(u64::MAX).get(), 0);
    assert_eq!(full.get(), u64::MAX);
    assert_eq!(U64::<0, 0>::mask(0).checked_sub(0).map(U64::get), Some(0));
    assert_eq!(full.checked_sub(0).map(U64::get), Some(u64::MAX));
}

#[test]
fn stops_at_last_identity() {
    let before = Generation::from_raw(u32::MAX - 1);
    let last = (before.next()).expect("the final generation must remain representable");
    assert_eq!(last.get(), u32::MAX);
    assert!((last.next()).is_none());
    assert!((Generation::<0>::INITIAL.next()).is_none());
    let before = Epoch::new(
        NonZero::new(u64::MAX - 1).expect("nonzero identity"),
        ThreadBound::NEW,
    );
    let last = before.checked_add(1).expect("final epoch");
    assert_eq!(last.get().get(), u64::MAX);
    assert!(last.checked_add(1).is_none());
}
