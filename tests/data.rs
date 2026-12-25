use o3::{
    data::{line, map},
    proof::range,
};
use std::hash;

pub mod common;

type Rows = line::Rows<u32, 2>;

/// where a row may go, in the numbers of the lists of `Lanes`
const WAYS: [(usize, usize); 14] = [
    (3, 0),
    (3, 1),
    (3, 2),
    (0, 3),
    (1, 3),
    (2, 3),
    (0, 0),
    (1, 1),
    (0, 1),
    (1, 0),
    (0, 2),
    (1, 2),
    (5, 4),
    (4, 5),
];

/// three rows and where each hangs: two lines, a stack, none of these; the line of the other lane, not in it
struct Lanes {
    rows: Rows,
    lines: [line::Line<u32, 0>; 2],
    free: line::Stack<u32, 0>,
    far: line::Line<u32, 1>,
    want: [Vec<u32>; 6],
    own: [u32; 3],
}

impl Lanes {
    /// the row at place `k` of a list, or one that is not there, is told to go to another
    fn step(&mut self, (from, to): (usize, usize), k: usize, is_other: bool) {
        let Self {
            rows,
            lines,
            free,
            far,
            want,
            own,
        } = self;
        let there = match (from, to) {
            (0 | 1, 3) if is_other => want[from].first(),
            (2, _) => want[2].last(),
            _ => want[from].get(k),
        };
        let is_near = |n: &u32| from < 2 && want[1 - from].contains(n);
        let mut others = (0..3).filter(|n| !want[from].contains(n) && !is_near(n));
        let Some(n) = there.copied().or_else(|| others.next()) else {
            return;
        };
        let at = rows.key(n).expect("a row");
        let gone = want[from].iter().position(|at| *at == n);
        let gone = gone.map(|at| want[from].remove(at));
        want[to].extend(gone);
        let [one, two] = lines.each_mut();
        let got = match (from, to) {
            (3, 0 | 1) if is_other => {
                want[to].rotate_right(gone.iter().len());
                lines[to].push_front(rows, at)
            }
            (3, 0 | 1) => lines[to].push_back(rows, at),
            (3, _) => free.push(rows, at),
            (0 | 1, 3) if is_other => lines[from].pop_front(rows).map(|(_, own)| own),
            (0 | 1, 3) => lines[from].remove(rows, at),
            (0, 1) => two.take(one, rows, at),
            (1, 0) => one.take(two, rows, at),
            (0 | 1, 2) => free.take(&mut lines[from], rows, at),
            (0 | 1, _) => lines[from].renew(rows, at),
            (2, _) if is_other => {
                let room = free.room(rows).expect("memory");
                if gone.is_none() {
                    return drop(room);
                }
                own[n as usize] += 10;
                return assert!(room.push(own[n as usize]) == at);
            }
            (2, _) => free.pop(rows).map(|(_, own)| own),
            (4, _) => far.remove(rows, at),
            _ => far.push_back(rows, at),
        };
        assert_eq!(got.copied(), gone.map(|n| own[n as usize]));
    }

    fn check(&mut self) {
        let Self {
            rows, lines, own, ..
        } = self;
        let pairs = |list: &Vec<u32>| list.iter().map(|n| (*n, own[*n as usize])).collect();
        let [one, two, _, _, far, _]: [Vec<_>; 6] = self.want.each_ref().map(pairs);
        hangs(rows, &lines[0], &one);
        hangs(rows, &lines[1], &two);
        hangs(rows, &self.far, &far);
        found::<0>(rows, &[one, two].concat());
        found::<1>(rows, &far);
    }
}

fn hangs<const I: usize>(rows: &mut Rows, line: &line::Line<u32, I>, want: &[(u32, u32)]) {
    let list = line.iter(rows).map(|(at, own)| (at.number(), *own));
    assert!(list.eq(want.iter().copied()));
    let mut walk = line.walk(rows);
    for (n, own) in want {
        assert!(
            walk.step()
                .is_some_and(|(at, held)| at.number() == *n && held == own)
        );
    }
    assert!(walk.step().is_none());
    let ends = [line.front(), line.back()].map(|at| at.map(|at| at.number()));
    assert_eq!(ends, [want.first(), want.last()].map(|own| Some(own?.0)));
    let size = (line.len() as usize, line.is_empty());
    assert_eq!(size, (want.len(), want.is_empty()));
}

fn found<const I: usize>(rows: &mut Rows, held: &[(u32, u32)]) {
    for n in [0, 1, 2, 3, u32::MAX] {
        let want = held.iter().find(|own| own.0 == n);
        let found = rows.find::<I>(n).map(|(at, own)| (at.number(), *own));
        assert_eq!(found.as_ref(), want);
        let linked = rows.key(n).and_then(|at| rows.linked::<I>(at));
        assert_eq!(linked, want.map(|own| &own.1));
    }
}

/// all that can be done with a row, in each order in which three can hang
#[test]
fn lines() {
    use std::collections::HashMap;
    let mut rows = line::Rows::BLANK;
    let own = [0, 1, 2].map(|n| rows.room().expect("memory").push(n).number());
    let mut all = Lanes {
        rows,
        lines: [line::Line::BLANK; 2],
        free: line::Stack::BLANK,
        far: line::Line::BLANK,
        want: [&[][..], &[], &[], &own, &[], &own].map(Vec::from),
        own,
    };
    let mut seen = HashMap::new();
    for _ in 0..20_000 {
        let [one, two, held, ..] = all.want.each_ref().map(Vec::len);
        let turn: &mut usize = seen.entry([one, two, held]).or_default();
        let (way, work) = (*turn / 6 % WAYS.len(), *turn);
        *turn += 1;
        all.step(WAYS[way], work / 2 % 3, work % 2 == 0);
        all.check();
    }
    seen.retain(|_, turns| *turns >= 6 * WAYS.len());
    assert_eq!(seen.len(), 1 + 3 + 6 + 10);
    let Lanes { mut rows, own, .. } = all;
    for (at, held) in rows.iter_mut() {
        *held += at.number();
    }
    let list = rows.iter().map(|(at, held)| (at.number(), *held));
    assert!(list.eq((0..3).map(|n| (n, own[n as usize] + n))));
    assert!(rows.key(3).is_none() && rows.key(u32::MAX).is_none());
    let [one, two] = [0, 2].map(|n| rows.key(n).expect("a row"));
    rows[two] = 7;
    assert!(one != two && rows[two] == 7 && rows[one] == own[0]);
}

fn queue<const N: usize>(dice: &mut common::Dice) {
    use o3::data::queue::Queue;
    use std::collections::VecDeque;
    let mut real = Queue::<_, N>::BLANK;
    let mut want = VecDeque::new();
    for turn in 0..1_000 {
        if dice.below(2) == 0 {
            assert_eq!(real.pop_front(), want.pop_front());
        } else if let Some(mut room) = real.room() {
            assert_eq!(room.back(), want.back_mut());
            assert_eq!(*room.push(turn), turn);
            want.push_back(turn);
        } else {
            assert_eq!(want.len(), N);
        }
        let size = (real.len(), real.is_empty());
        assert_eq!(size, (want.len(), want.is_empty()));
        assert_eq!(real.back(), want.back());
        assert_eq!(real.back_mut(), want.back_mut());
        for at in (0..=2 * N).chain([usize::MAX]) {
            assert_eq!(real.get(at), want.get(at));
            assert_eq!(real.get_mut(at), want.get_mut(at));
        }
    }
}

#[test]
fn queues() {
    let mut dice = common::Dice::default();
    queue::<1>(&mut dice);
    queue::<2>(&mut dice);
    queue::<4>(&mut dice);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Name(u64, usize);

impl map::Coded for Name {
    fn code(&self) -> u64 {
        self.0
    }
}

/// names whose homes are one, lie around the last cell or differ in high bits alone
#[test]
fn chart() {
    let mut dice = common::Dice::default();
    for (limit, homes) in [
        (0, [0; 6]),
        (4, [0; 6]),
        (4, [7, 0, 1, 7, 2, 6]),
        (4, [5, 7, 6, 5, 1 << 32 | 7, 0]),
    ] {
        use o3::data::map::Chart;
        let limit = range::Fitted::try_new(limit).expect("a few rows");
        let mut chart = Chart::new(limit).expect("memory");
        let mut want = [None; 6];
        for turn in 0..5_000 {
            use o3::data::map::Entry;
            let at = dice.below(6);
            let name = Name(homes[at], at);
            let live = want.iter().flatten().count() as u32;
            match chart.entry(name) {
                Ok(Entry::Vacant(row)) => {
                    assert!(want[at].is_none() && live < limit.get());
                    want[at] = Some(*row.insert(turn));
                }
                Ok(Entry::Occupied(mut row)) if turn % 3 == 0 => {
                    assert_eq!(want[at].replace(turn), Some(*row.get()));
                    *row.get() = turn;
                }
                Ok(Entry::Occupied(row)) => {
                    assert_eq!(Some(row.take()), want[at].take().map(|value| (name, value)));
                }
                Err(full) => assert!(want[at].is_none() && limit == live && full.cap.get() == live),
            }
            for (at, value) in want.iter().enumerate() {
                let name = Name(homes[at], at);
                assert_eq!(chart.seek(&name), value.as_ref());
                assert_eq!(chart.find(&name).map(|mut row| *row.get()), *value);
            }
        }
    }
}

/// two keys may have one hash
#[derive(Default)]
struct Odd(u64);

impl hash::Hasher for Odd {
    fn write(&mut self, bytes: &[u8]) {
        self.0 = u64::from(bytes[0] % 2);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

/// three of each key at most, and five keys
#[test]
fn counts() {
    use o3::data::map::{Counts, Permit};
    use std::{hash::BuildHasherDefault, num::NonZeroU32};
    let most = NonZeroU32::new(3).expect("three");
    let salt = BuildHasherDefault::<Odd>::default();
    let counts = Counts::new(salt, range::Fitted::fixed::<5>(), most);
    let mut counts = counts.expect("memory");
    let mut held: Vec<(usize, Permit<usize>)> = Vec::new();
    let mut dice = common::Dice::default();
    for _ in 0..20_000 {
        let live = |key| held.iter().filter(|one| one.0 == key).count();
        let key = dice.below(8);
        if dice.below(4) == 0 && !held.is_empty() {
            drop(held.swap_remove(dice.below(held.len())));
            continue;
        }
        let is_free = match live(key) {
            0 => (0..8).filter(|key| live(*key) != 0).count() < 5,
            more => more < 3,
        };
        let permit = counts.take(key);
        assert_eq!(permit.is_ok(), is_free);
        held.extend(permit.map(|permit| (key, permit)));
    }
}

/// sets of the numbers up to `N` beside the bits of one number
fn bits<const W: usize, const N: usize>(dice: &mut common::Dice) {
    use o3::data::set::Bitset;
    let key = |at: u32| range::Fitted::try_new(at + 1).expect("a number of the set");
    let make = |word| {
        use o3::{data::set::Bits, proof::Primal as _};
        let mut all = Bitset::<W, N>::BLANK;
        for at in Bits(word) {
            use o3::proof::outcome::Alike;
            assert_eq!(all.insert(key(at)), Ok(()));
            assert_eq!(all.insert(key(at)), Err(Alike));
        }
        all
    };
    let low = |count| u128::MAX.unbounded_shr(128 - count);
    let all = low(N as u32);
    assert_eq!(Bitset::<W, N>::ALL, make(all));
    let word = |dice: &mut common::Dice| u128::from(dice.word()) << 64 | u128::from(dice.word());
    let words = [0, all, word(dice) & all, word(dice) & word(dice) & all];
    for (a, b) in words.into_iter().flat_map(|a| words.map(|b| (a, b))) {
        let (one, two) = (make(a), make(b));
        assert_eq!(one == two, a == b);
        assert_eq!(one.union(two), make(a | b));
        assert_eq!(one.common(two), make(a & b));
        assert_eq!(one.without(two), make(a & !b));
        assert_eq!(
            (one.count().get().into(), one.is_empty()),
            (a.count_ones(), a == 0)
        );
        let first = (a != 0).then(|| (key(a.trailing_zeros()), make(a & (a - 1))));
        assert_eq!(one.split_first(), first);
        for at in 0..N as u32 {
            assert_eq!(one.contains(key(at)), a >> at & 1 == 1);
            assert_eq!(Bitset::<W, N>::one(key(at)), make(1 << at));
            let count = range::Fitted::try_new(at).expect("a count");
            assert_eq!(Bitset::<W, N>::prefix(count), make(low(at)));
        }
    }
}

#[test]
fn sets() {
    let mut dice = common::Dice::default();
    bits::<1, 0>(&mut dice);
    bits::<2, 9>(&mut dice);
    bits::<16, 128>(&mut dice);
}

fn grove<const N: usize, const W: usize>(dice: &mut common::Dice) {
    use o3::data::set::Grove;
    use std::collections::BTreeSet;
    let real = Grove::<N, W>::new().expect("memory");
    let mut want = BTreeSet::new();
    let key = |at: usize| range::Fitted::try_new(at as u64).expect("a key");
    let mut last = 0;
    for turn in 0..8_000 {
        use o3::proof::outcome::Dry;
        let mut any = || {
            let edge = [1, 64, 4096, 1 << 18, N][dice.below(5)] + dice.below(4);
            let at = [edge, 2 + dice.below(N)][turn % 2];
            (at - 1).clamp(1, N)
        };
        let (from, to) = (any(), any());
        let more = [1, 3, 5][turn / 500 % 3];
        if dice.below(6) < more {
            real.insert(key(from));
            want.insert(from);
        } else if dice.below(2) == 0 {
            use std::ops::Bound;
            let after = want.range((Bound::Excluded(last), Bound::Unbounded));
            let next = after.chain(&want).next().copied();
            last = next.unwrap_or(last);
            assert_eq!(real.take(), next.map(key).ok_or(Dry));
            want.remove(&last);
        } else {
            let next = want.range(from..).next().copied();
            let next = next.filter(|at| *at <= to);
            assert_eq!(real.first(key(from), key(to)), next.map(key).ok_or(Dry));
            assert_eq!(real.within(key(from), key(to)), next.map(key).ok_or(Dry));
            want.remove(&next.unwrap_or(0));
        }
        assert_eq!(real.is_empty(), want.is_empty());
    }
}

/// around the ends of words and of tiers
#[test]
fn groves() {
    let mut dice = common::Dice::default();
    grove::<1, 1>(&mut dice);
    grove::<64, 1>(&mut dice);
    grove::<65, 3>(&mut dice);
    grove::<4097, 68>(&mut dice);
    grove::<262_145, 4165>(&mut dice);
}

/// day after day through four hundred years, from which on all comes again
#[test]
fn days() {
    use o3::data::Date;
    for (first, (mut year, mut month, mut day)) in [
        (i32::MIN, (-5_877_641, 6, 23)),
        (0, (1970, 1, 1)),
        (i32::MAX - 146_097, (5_881_180, 7, 11)),
    ] {
        for date in first..=first + 146_097 {
            let (y, m, d) = Date(date).split();
            assert_eq!((y, m.get().get(), d.get().get()), (year, month, day));
            assert_eq!(Date::new(year, month, day), Some(Date(date)));
            let is_long = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
            let last = match month {
                2 => 28 + u8::from(is_long),
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            for (month, day) in [(month, 0), (month, last + 1), (0, day), (13, day)] {
                assert_eq!(Date::new(year, month, day), None);
            }
            day += 1;
            if day > last {
                (month, day) = (month + 1, 1);
            }
            if month > 12 {
                (year, month) = (year + 1, 1);
            }
        }
    }
    for (year, month, day) in [
        (-5_877_641, 6, 22),
        (5_881_580, 7, 12),
        (i32::MIN, 1, 1),
        (i32::MAX, 12, 31),
        (0, u8::MAX, u8::MAX),
    ] {
        assert_eq!(Date::new(year, month, day), None);
    }
}

/// what is put behind and taken off the front is what a list would hold
#[test]
fn rest() {
    use o3::data::bytes::Rest;
    let mut dice = common::Dice::default();
    let mut real = Rest::<Vec<u8>>::default();
    let mut want = Vec::new();
    for _ in 0..2_000 {
        let word = dice.word().to_le_bytes();
        let more = &word[..dice.below(9)];
        real.put(more);
        want.extend(more);
        for byte in real.as_mut().iter_mut().chain(&mut want) {
            *byte ^= 1;
        }
        let gone = dice.below(want.len() + 1);
        real.take(gone);
        want.drain(..gone);
        assert_eq!(real.as_ref(), want);
        assert!((want.len()..512).contains(&real.capacity()));
    }
    real.take(usize::MAX - 100);
    assert!(real.as_ref().is_empty() && real.as_mut().is_empty());
}
