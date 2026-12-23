use o3::proof::{Primal as _, outcome, range, width};
use std::num;

#[test]
fn widths() {
    fn ends<W: width::Bitwidth, const HIGH: u64>() {
        assert_eq!(W::MOST.min(u64::MAX.into()), HIGH.into());
        for n in [W::LEAST, HIGH.into()] {
            let word = range::Fitted::<W, range::Between<0, HIGH>>::try_new(n).expect("an end");
            let whole = word.fit::<u64, range::Degree<{ usize::MAX }>>();
            assert_eq!(whole.get(), n as u64);
            assert!(word.fit::<W, range::Between<0, HIGH>>().get() == word.get());
        }
        if W::LEAST != 0 {
            assert!(matches!(
                range::Fitted::<W, range::Between<0, HIGH>>::try_new(0),
                Err(outcome::Diverge::Lesser(0))
            ));
        }
    }
    fn pair<W: width::Bitwidth, const HIGH: u64>() {
        ends::<W, HIGH>();
        ends::<W::Ordinate, HIGH>();
    }
    pair::<u8, { u8::MAX as u64 }>();
    pair::<u16, { u16::MAX as u64 }>();
    pair::<u32, { u32::MAX as u64 }>();
    pair::<u64, { u64::MAX }>();
    pair::<u128, { u64::MAX }>();
    pair::<usize, { usize::MAX as u64 }>();
    pair::<i8, { i8::MAX as u64 }>();
    pair::<i16, { i16::MAX as u64 }>();
    pair::<i32, { i32::MAX as u64 }>();
    pair::<i64, { i64::MAX as u64 }>();
    pair::<i128, { u64::MAX }>();
    pair::<isize, { isize::MAX as u64 }>();
}

#[test]
fn bounds() {
    type Byte = range::Fitted<i8, range::Between<0, 127>>;
    assert!(matches!(
        Byte::try_new(i128::MIN),
        Err(outcome::Diverge::Lesser(i128::MIN))
    ));
    assert!(matches!(Byte::try_new(0), Ok(n) if n == 0));
    let max = Byte::try_new(i8::MAX).expect("inclusive maximum");
    assert!(max.fit::<u16, range::Between<0, 127>>() == 127);
    assert!(matches!(
        Byte::try_new(128),
        Err(outcome::Diverge::Above(128))
    ));
    assert!(matches!(
        Byte::try_new(u128::MAX),
        Err(outcome::Diverge::Above(u128::MAX))
    ));
    assert!(matches!(
        range::Fitted::<num::NonZeroU8, range::Between<0, 255>>::try_new(0),
        Err(outcome::Diverge::Lesser(0))
    ));
}

#[test]
fn positive() {
    use std::num::{NonZeroI64, NonZeroU16};

    type Signed = range::Fitted<NonZeroI64, range::Between<1, { i64::MAX as u64 }>>;
    let last = Signed::try_new(i64::MAX as u64).expect("signed maximum");
    assert_eq!(last.get(), NonZeroI64::MAX);
    assert!(last.fit::<u64, range::Degree<{ usize::MAX }>>() == i64::MAX as u64);
    assert!(matches!(
        Signed::try_new(1u64 << 63),
        Err(outcome::Diverge::Above(n)) if n == 1u64 << 63
    ));
    assert!(matches!(
        Signed::try_new(i64::MIN),
        Err(outcome::Diverge::Lesser(i64::MIN))
    ));
    type Status = range::Fitted<NonZeroU16, range::Between<100, 599>>;
    assert_eq!(Status::try_new(100u8), Ok(Status::fixed::<100>()));
    assert_eq!(Status::try_new(599u64), Ok(Status::fixed::<599>()));
    assert!(matches!(
        Status::try_new(99),
        Err(outcome::Diverge::Lesser(99))
    ));
    assert!(matches!(
        Status::try_new(600),
        Err(outcome::Diverge::Above(600))
    ));
}

#[test]
fn probing() {
    use o3::proof::capacity::Probing;

    type Rows = range::Fitted<u32, Probing>;
    assert_eq!(Rows::fixed::<{ Probing::LIMIT }>().get(), 1 << 30);
    for count in [(1 << 30) + 1, u32::MAX as usize, u32::MAX as usize + 1] {
        assert!(matches!(
            Rows::try_new(count),
            Err(outcome::Diverge::Above(n)) if n == count
        ));
    }
}

#[test]
fn slices() {
    use o3::proof::range::Reach;

    const SHORT: range::Slice<'static, 3> = range::Slice::prefix(b"abcd");
    assert_eq!(SHORT.bytes(), b"abc");
    assert!(SHORT.count() == 3);
    assert_eq!(
        range::Slice::<3>::try_new(b"abcd"),
        Err(outcome::Dearth { need: 4, spare: 3 })
    );
    assert_eq!(SHORT.widen::<8>().bytes(), b"abc");
    assert!(range::Slice::<0>::prefix(b"bytes").bytes().is_empty());
    assert_eq!(Reach::bytes(&[0u32; 3]).get(), 12);
}

#[test]
fn short() {
    use std::array::from_fn;
    let text: [u8; 20] = from_fn(|at| (at * 37 + 130) as u8);
    for (len, fill) in (0..=20).flat_map(|len| [0, 7, 0xff].map(|fill| (len, fill))) {
        let mut want = [fill; 16];
        let most = len.min(want.len());
        want[..most].copy_from_slice(&text[..most]);
        let word = range::Slice::<16>::prefix(&text[..len]).word(fill);
        assert_eq!(word.to_le_bytes(), want, "{len} {fill}");
    }
}

#[test]
fn degrees() {
    type Four = range::Degree<4>;
    assert_eq!(range::Degree::<0b1010>::mask(0b1100).get(), 8);
    assert_eq!(range::Degree::<0>::mask(usize::MAX).get(), 0);
    let full = range::Fitted::<usize, range::Degree<2>>::FULL;
    assert_eq!(range::Degree::<5>::shift(full).get().get(), 5);
    let three = range::Fitted::<usize, Four>::fixed::<3>();
    assert_eq!(range::Degree::remain(three).get(), 1);
    assert_eq!(
        range::Fitted::<usize, Four>::try_from(4),
        Ok(range::Fitted::FULL)
    );
    assert_eq!(
        range::Fitted::<usize, Four>::try_from(5),
        Err(outcome::Dearth { need: 5, spare: 4 })
    );
}

#[test]
fn amounts() {
    let start = range::Fitted::<u8, range::Between<4, 8>>::fixed::<4>();
    assert!(matches!(start.amount::<u8, _>(4), Ok(n) if n == 4));
    assert!(matches!(
        start.amount::<u8, _>(0),
        Err(outcome::Diverge::Lesser(0))
    ));
    assert!(matches!(
        start.amount::<u8, _>(5),
        Err(outcome::Diverge::Above(outcome::Dearth { need: 5, spare })) if spare == 4
    ));
}

#[test]
fn ordinals() {
    use o3::proof::outcome::Crowded;

    type Count = range::Fitted<u8, range::Degree<255>>;
    assert!(matches!(Count::ZERO.next(), Ok(n) if n == num::NonZeroU8::MIN));
    let full = Count::fixed::<255>();
    assert!(matches!(full.next(), Err(Crowded { cap }) if cap == 255));
    assert!(matches!(
        full.amount::<num::NonZeroU8, _>(0),
        Err(outcome::Diverge::Lesser(0))
    ));
    assert!(matches!(full.amount::<num::NonZeroU8, _>(255), Ok(n) if n == num::NonZeroU8::MAX));
    let mut walk = full.walk();
    for prior in 0..255 {
        assert!(walk.next().expect("remaining ordinal").prior() == prior);
    }
    assert!(walk.next().is_none());
    let mut last = 3;
    for ordinal in Count::fixed::<3>().walk().rev() {
        assert_eq!(ordinal.get().get(), last);
        last -= 1;
    }
    assert_eq!(last, 0);
    let max = range::Fitted::<usize, range::Degree<{ usize::MAX }>>::FULL;
    use std::num::NonZeroUsize;
    let last = max
        .amount::<NonZeroUsize, _>(u64::MAX)
        .expect("last machine word");
    assert_eq!(last.get(), NonZeroUsize::MAX);
    assert!(last.prior() == usize::MAX - 1);
}

#[test]
fn millis() {
    use o3::proof::{outcome::Dry, range::Tenure};
    use std::{num::NonZeroU64, time::Duration};

    assert_eq!(Tenure::try_new(Duration::ZERO), Err(Dry));
    let tick = Duration::from_nanos(1);
    let limit = Duration::from_millis(u64::MAX);
    for (span, expected) in [
        (tick, NonZeroU64::MIN),
        (
            Duration::from_secs(1) - tick,
            NonZeroU64::new(1000).expect("one second"),
        ),
        (limit, NonZeroU64::MAX),
    ] {
        let held = Tenure::try_new(span).expect("positive duration");
        assert_eq!(Duration::from(held), span);
        assert_eq!(held.ceil(), Ok(expected));
    }
    for span in [limit + tick, Duration::MAX] {
        let held = Tenure::try_new(span).expect("positive duration");
        assert_eq!(held.ceil(), Err(span));
    }
}

#[test]
fn blank() {
    use std::mem::MaybeUninit;

    assert_eq!(<[Option<u8>; 2]>::BLANK, [None, None]);
    let (mut slot, text) = <(MaybeUninit<u8>, String)>::BLANK;
    assert_eq!((*slot.write(7), text.as_str()), (7, ""));
}
