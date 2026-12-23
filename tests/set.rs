use o3::{
    data::set,
    proof::{Primal as _, outcome, range},
};
use std::num;

pub mod common;

type Key<const N: usize> = range::Fitted<num::NonZeroU32, range::Degree<N>>;

fn key<const N: usize>(at: usize) -> Key<N> {
    Key::try_new(at as u64).expect("key")
}

#[test]
fn members() {
    use o3::proof::outcome::Alike;
    let mut bits = set::Bitset::<2, 9>::BLANK;
    let high = range::Fitted::fixed::<9>();
    let low = range::Fitted::fixed::<3>();
    assert_eq!(bits.split_first(), None);
    assert!(!bits.contains(high));
    assert_eq!(bits.insert(high), Ok(()));
    assert_eq!(bits.insert(high), Err(Alike));
    assert_eq!(bits.insert(low), Ok(()));
    assert!(bits.contains(low) && bits.count().get() == 2);
    let last = set::Bitset::one(high);
    assert_eq!(bits.split_first(), Some((low, last)));
    assert_eq!(last.split_first(), Some((high, set::Bitset::BLANK)));
    assert!(last.without(last).is_empty());
}

#[test]
fn limits() {
    let high = range::Fitted::fixed::<128>();
    let low = range::Fitted::fixed::<1>();
    let ends = set::Bitset::<16, 128>::one(high).union(set::Bitset::one(low));
    let mut left = set::Bitset::ALL.without(ends);
    assert_eq!(set::Bitset::<16, 128>::ALL.count().get(), 128);
    assert_eq!(left.count().get(), 126);
    assert!(left.common(ends).is_empty());
    assert_eq!((left.insert(low), left.insert(high)), (Ok(()), Ok(())));
    assert_eq!(left, set::Bitset::ALL);
    let first = set::Bitset::<16, 128>::prefix(range::Fitted::fixed::<127>());
    assert_eq!(left.without(first), set::Bitset::one(high));
    assert!(set::Bitset::<1, 0>::ALL.is_empty());
}

fn sweep<const N: usize, const W: usize>() {
    let rows = set::Grove::<N, W>::new().expect("words");
    assert!(rows.is_empty());
    assert_eq!(rows.take(), Err(outcome::Dry));
    assert_eq!(rows.within(key(1), key(N)), Err(outcome::Dry));
    let mut some = vec![1, 63, 64, 65, 4096, 4097, 65536, 262144, N];
    some.retain(|at| *at <= N);
    some.sort_unstable();
    some.dedup();
    let steps = (1..=N).step_by(1 + N / 5_000);
    for at in steps.chain(some.clone()) {
        rows.insert(key(at));
        assert_eq!(rows.take(), Ok(key(at)));
        for &at in some.iter().rev() {
            rows.insert(key(at));
            rows.insert(key(at));
            assert!(!rows.is_empty());
        }
        let behind = some.partition_point(|mark| *mark <= at);
        for next in some[behind..].iter().chain(&some[..behind]) {
            assert_eq!(rows.take(), Ok(key(*next)));
        }
        assert_eq!(rows.take(), Err(outcome::Dry));
    }
    for at in (1..=N).rev() {
        rows.insert(key(at));
    }
    for at in 1..=N {
        assert_eq!(rows.take(), Ok(key(at)));
    }
    assert!(rows.is_empty());
}

#[test]
fn levels() {
    sweep::<1, 1>();
    sweep::<2, 1>();
    sweep::<63, 1>();
    sweep::<64, 1>();
    sweep::<65, 3>();
    sweep::<257, 6>();
    sweep::<4096, 65>();
    sweep::<4097, 68>();
    sweep::<65536, 1041>();
    sweep::<262145, 4165>();
}

#[test]
fn within() {
    let rows = set::Grove::<130, 4>::new().expect("words");
    for at in [3, 70, 130] {
        rows.insert(key(at));
    }
    assert_eq!(rows.within(key(1), key(2)), Err(outcome::Dry));
    assert_eq!(rows.within(key(3), key(3)), Ok(key(3)));
    assert_eq!(rows.within(key(3), key(3)), Err(outcome::Dry));
    assert_eq!(rows.within(key(4), key(130)), Ok(key(70)));
    assert_eq!(rows.within(key(64), key(129)), Err(outcome::Dry));
    assert!(!rows.is_empty());
    assert_eq!(rows.within(key(128), key(130)), Ok(key(130)));
    assert!(rows.is_empty());
}

#[test]
fn pairs() {
    for members in [
        &[][..],
        &[1],
        &[3, 70, 130],
        &[64, 65],
        &[128, 129],
        &[2, 63, 66, 127, 130],
        &[130],
    ] {
        let rows = set::Grove::<130, 4>::new().expect("words");
        for at in members {
            rows.insert(key(*at));
        }
        for from in 1..=130 {
            for to in 1..=130 {
                let want = members.iter().copied().find(|at| from <= *at && *at <= to);
                let want = want.map(key).ok_or(outcome::Dry);
                assert_eq!(rows.first(key(from), key(to)), want);
                assert_eq!(rows.within(key(from), key(to)), want);
                if let Ok(key) = want {
                    rows.insert(key);
                }
            }
            let is_in = members.contains(&from);
            assert_eq!(rows.remove(key(from)).is_ok(), is_in);
            assert_eq!(rows.within(key(from), key(from)), Err(outcome::Dry));
            if is_in {
                rows.insert(key(from));
            }
        }
    }
}

#[test]
fn tiers() {
    use common::Dice;
    use std::collections::BTreeSet;

    const ROWS: usize = 1 << 19 | 77;
    const WORDS: usize = set::Grove::<ROWS, 0>::WORDS;
    let rows = set::Grove::<ROWS, WORDS>::new().expect("words");
    let mut members = BTreeSet::new();
    let mut dice = Dice::default();
    let mut next = |most| dice.below(most);
    let mut last = 0;
    for turn in 0..60_000 {
        let from = 1 + next(ROWS);
        let width = [1, 64, 700, 5_000, 300_000, ROWS][next(6)];
        let to = (from + next(width)).min(ROWS);
        let (want, got) = if turn % 3 == 0 {
            use std::ops::Bound;
            let after = members.range((Bound::Excluded(last), Bound::Unbounded));
            let want = after.chain(&members).next().copied();
            last = want.unwrap_or(last);
            (want, rows.take())
        } else {
            let want = members.range(from..=to).next().copied();
            let first = rows.first(key(from), key(to));
            assert_eq!(first, want.map(key).ok_or(outcome::Dry));
            (want, rows.within(key(from), key(to)))
        };
        assert_eq!(got, want.map(key).ok_or(outcome::Dry), "{from}..={to}");
        if let Some(at) = want {
            members.remove(&at);
        }
        if turn % 5 < 4 {
            let at = 1 + next(ROWS);
            rows.insert(key(at));
            members.insert(at);
        }
        if turn % 7 == 0 {
            let next = members.range(from..).next().copied();
            let one = next.filter(|_| turn % 2 == 0).unwrap_or(from);
            assert_eq!(rows.remove(key(one)).is_ok(), members.remove(&one));
        }
        assert_eq!(rows.is_empty(), members.is_empty());
    }
    let behind = members.split_off(&(last + 1));
    for at in behind.into_iter().chain(members) {
        assert_eq!(rows.take(), Ok(key(at)));
    }
    assert!(rows.is_empty());
}
