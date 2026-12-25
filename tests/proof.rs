use o3::proof::{outcome, range, region, width};
use std::{fmt, num};

/// all numbers of sixteen bits, asked of a range that begins and ends within them
fn asked<W: width::Bitwidth, C: range::Clause>(least: i16, most: i16) {
    for n in i16::MIN..=i16::MAX {
        match range::Fitted::<W, C>::try_new(n) {
            Ok(held) => {
                assert!((least..=most).contains(&n));
                assert!(held.fit::<u64, range::Degree<{ usize::MAX }>>() == n as u64);
            }
            Err(outcome::Diverge::Lesser(same)) => assert!(n < least && same == n),
            Err(outcome::Diverge::Above(same)) => assert!(n > most && same == n),
        }
    }
    let wide = range::Fitted::<W, C>::try_new(u128::MAX);
    assert!(matches!(wide, Err(outcome::Diverge::Above(u128::MAX))));
}

#[test]
fn ranges() {
    use std::num::NonZeroI64;
    asked::<u8, range::Between<4, 200>>(4, 200);
    asked::<num::NonZeroU8, range::Between<0, 255>>(1, 255);
    asked::<NonZeroI64, range::Degree<300>>(1, 300);
    asked::<i8, range::Degree<127>>(0, 127);
}

fn seven<W: width::Given<7> + fmt::Display>() -> u64 {
    let few = range::Fitted::<W, range::Degree<9>>::fixed::<7>();
    assert_eq!(few.to_string(), "7");
    few.fit::<_, range::Degree<9>>().get()
}

/// a constant as each type that one can be
#[test]
fn fixed() {
    use std::num::{NonZeroU16, NonZeroU32, NonZeroU128, NonZeroUsize};
    assert_eq!([seven::<u8>(), seven::<u16>(), seven::<u32>()], [7; 3]);
    assert_eq!([seven::<u64>(), seven::<u128>(), seven::<usize>()], [7; 3]);
    assert_eq!([seven::<i8>(), seven::<i16>(), seven::<i32>()], [7; 3]);
    assert_eq!([seven::<i64>(), seven::<num::NonZeroU8>()], [7; 2]);
    assert_eq!(seven::<isize>(), 7);
    assert_eq!([seven::<NonZeroU16>(), seven::<NonZeroU32>()], [7; 2]);
    assert_eq!([seven::<num::NonZeroU64>(), seven::<NonZeroU128>()], [7; 2]);
    assert_eq!(seven::<NonZeroUsize>(), 7);
}

/// from nothing to the last one, and what comes before each
#[test]
fn counting() {
    use o3::proof::outcome::Crowded;
    let mut count = range::Fitted::<u8, range::Degree<255>>::ZERO;
    for n in 1..=u8::MAX {
        let next = count.next().expect("one more");
        assert!(next.get().get() == n && next.prior() == usize::from(n) - 1);
        count = next.fit();
        assert!(count.walk().map(|one| one.get().get()).eq(1..=n));
    }
    assert_eq!(count.next(), Err(Crowded { cap: count }));
}

/// so many out of a number, in a range that does not begin with nothing
#[test]
fn amounts() {
    type Few = range::Fitted<u8, range::Between<4, 9>>;
    for (have, need) in (4..=9u8).flat_map(|have| (0..=10u8).map(move |need| (have, need))) {
        let spare = Few::try_new(have).expect("within");
        let want = match need {
            ..4 => Err(outcome::Diverge::Lesser(need)),
            _ if need > have => Err(outcome::Diverge::Above(outcome::Dearth { need, spare })),
            _ => Ok(need.into()),
        };
        assert_eq!(spare.amount::<u16, _>(need).map(range::Fitted::get), want);
    }
}

/// a length asked of a place, a part of its bits, and what is left behind it
#[test]
fn lengths() {
    type Four = range::Fitted<usize, range::Degree<4>>;
    for need in 0..=9 {
        let short = outcome::Dearth { need, spare: 4 };
        let want = if need > 4 { Err(short) } else { Ok(need) };
        assert_eq!(Four::try_from(need).map(range::Fitted::get), want);
        assert_eq!(range::Degree::<0b101>::mask(need).get(), need & 0b101);
        if let Ok(count) = Four::try_from(need) {
            assert_eq!(range::Degree::<7>::shift(count).get().get(), need + 3);
        }
    }
    assert!(Four::FULL == 4 && Four::ZERO == 0 && Four::ZERO != 4);
}

/// as many items as one block of memory can hold
#[test]
fn reach() {
    use o3::proof::range::Reach;
    type Count<T> = range::Fitted<usize, Reach<T>>;
    let most = isize::MAX as usize / 24;
    assert!(Count::<[u64; 3]>::FULL == most && Count::<()>::FULL == usize::MAX);
    assert!(Reach::bytes(&[0u32; 3]) == 12);
}

/// the front of a text, and that as one number with something behind it
#[test]
fn slices() {
    use std::array::from_fn;
    let text: [u8; 20] = from_fn(|at| (at * 37 + 130) as u8);
    for (len, fill) in (0..=20).flat_map(|len| [0, 7, 0xff].map(|fill| (len, fill))) {
        use o3::proof::range::Slice;
        let (text, most) = (&text[..len], len.min(16));
        let front = Slice::<16>::prefix(text);
        assert_eq!(
            (front.bytes(), front.widen::<20>().bytes()),
            (&text[..most], &text[..most])
        );
        assert!(front.count() == most);
        let short = outcome::Dearth {
            need: len,
            spare: 16,
        };
        let want = if len > 16 { Err(short) } else { Ok(front) };
        assert_eq!(Slice::try_new(text), want);
        let mut letters = [fill; 16];
        letters[..most].copy_from_slice(&text[..most]);
        assert_eq!(
            front.word(fill),
            u128::from_le_bytes(letters),
            "{len} {fill}"
        );
    }
}

/// a time that is there, in milliseconds that are never too few
#[test]
fn tenure() {
    use o3::proof::range::Tenure;
    use std::time::Duration;
    assert!(Tenure::try_new(Duration::ZERO).is_err());
    let (tick, long) = (Duration::from_nanos(1), Duration::from_millis(u64::MAX));
    let second = Duration::from_secs(1);
    for (time, want) in [
        (tick, Some(1)),
        (second - tick, Some(1000)),
        (second + tick, Some(1001)),
        (long, Some(u64::MAX)),
        (long + tick, None),
        (Duration::from_secs(u64::MAX), None),
    ] {
        let held = Tenure::try_new(time).expect("not zero");
        assert_eq!(Duration::from(held), time);
        assert_eq!(held.ceil().map(num::NonZeroU64::get), want.ok_or(time));
    }
}

struct Add(u32);

impl region::Enter<u32> for Add {
    type Bed<'d> = Option<&'d mut u32>;
    type Payout = u32;

    fn run<'d>(
        self,
        seed: region::Sprout<'d, ()>,
        root: &'d mut u32,
        bed: &'d mut Self::Bed<'d>,
    ) -> u32
    where
        Self: 'd,
    {
        let (_one, rest) = seed.split();
        let (_two, _three) = rest.split();
        let held = bed.insert(root);
        **held += self.0;
        **held
    }
}

/// what runs in a region may keep its root in the bed
#[test]
fn enter() {
    let mut root = 4;
    let said = region::Sprout::enter(&mut root, Add(5));
    assert_eq!((said, root), (9, 9));
}
