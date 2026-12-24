use o3::{data::map, proof::range};
use std::{collections, hash};

pub mod common;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Name<K> {
    tag: u64,
    key: K,
}

impl<K> map::Coded for Name<K> {
    fn code(&self) -> u64 {
        self.tag
    }
}

fn gone<K: Eq, V>(chart: &mut map::Chart<Name<K>, V>, key: &Name<K>) -> Option<(Name<K>, V)> {
    Some(chart.find(key)?.take())
}

#[test]
fn cluster() {
    let mut chart = map::Chart::new(range::Fitted::fixed::<4>()).expect("cells");
    let far = (1 << 32) | 7;
    let [a, b, c, d] = [(7, 1), (0, 2), (7, 3), (far, 4)].map(|(tag, key)| Name { tag, key });
    for key in [a, b, c, d] {
        let Ok(map::Entry::Vacant(row)) = chart.entry(key) else {
            panic!("distinct")
        };
        assert_eq!(*row.insert(key.key), key.key);
    }
    let extra = Name { tag: 7, key: 5 };
    assert!(matches!(chart.entry(extra), Err(full) if full.cap.get() == 4));
    let Ok(map::Entry::Occupied(mut row)) = chart.entry(c) else {
        panic!("there");
    };
    assert_eq!(*row.get(), 3);
    *row.get() = 30;
    assert_eq!(gone(&mut chart, &a), Some((a, 1)));
    assert_eq!(gone(&mut chart, &a), None);
    assert_eq!(chart.seek(&a), None);
    assert_eq!((chart.seek(&b), chart.seek(&c)), (Some(&2), Some(&30)));
    assert_eq!(chart.seek(&d), Some(&4));
    assert_eq!(gone(&mut chart, &b), Some((b, 2)));
    assert_eq!(chart.seek(&d), Some(&4));
}

fn paths(tags: [u64; 5]) {
    const TURNS: u32 = 7;
    for path in 0..tags.len().pow(TURNS) {
        let mut chart = map::Chart::new(range::Fitted::fixed::<4>()).expect("cells");
        let (mut there, mut left) = ([None; 5], path);
        for turn in 0..TURNS {
            let key = left % tags.len();
            left /= tags.len();
            let name = Name {
                tag: tags[key],
                key,
            };
            if let Some(value) = there[key].take() {
                assert_eq!(gone(&mut chart, &name), Some((name, value)), "{path}");
            } else if let Ok(map::Entry::Vacant(row)) = chart.entry(name) {
                there[key] = Some(*row.insert(turn));
            } else {
                assert_eq!(there.iter().flatten().count(), 4, "{path}");
            }
            for (key, value) in there.iter().enumerate() {
                let tag = tags[key];
                assert_eq!(chart.seek(&Name { tag, key }), value.as_ref(), "{path}");
            }
        }
    }
}

#[test]
fn ways() {
    paths([0; 5]);
    paths([0, 7, 7, 6, 0]);
    paths([7, 0, 1, 7, 2]);
    paths([5, 7, 6, 5, 1 << 32 | 7]);
}

#[test]
fn zero() {
    let mut chart = map::Chart::<_, ()>::new(range::Fitted::fixed::<0>()).expect("empty");
    let key = Name { tag: 0, key: () };
    assert!(matches!(chart.entry(key), Err(full) if full.cap.get() == 0));
    assert_eq!(chart.seek(&key), None);
    assert!(chart.find(&key).is_none());
}

#[test]
fn model() {
    let mut chart = map::Chart::new(range::Fitted::fixed::<24>()).expect("cells");
    let mut model = collections::HashMap::new();
    let mut dice = common::Dice::default();
    for turn in 0..200_000u32 {
        let seed = dice.word();
        let tag = [seed >> 61, 30 + (seed >> 62), u64::MAX - (seed >> 62)][(turn % 3) as usize];
        let key = Name {
            tag,
            key: (seed >> 40) as u8 % 5,
        };
        let name = (key.tag, key.key);
        assert_eq!(chart.seek(&key), model.get(&name));
        if seed >> 33 & 1 == 0 {
            let gone = gone(&mut chart, &key);
            assert_eq!(gone.map(|(_, value)| value), model.remove(&name));
        } else {
            match chart.entry(key) {
                Ok(map::Entry::Occupied(mut row)) => {
                    assert_eq!(model.get(&name), Some(&*row.get()))
                }
                Ok(map::Entry::Vacant(row)) => {
                    row.insert(turn);
                    assert!(model.insert(name, turn).is_none());
                }
                Err(_full) => assert_eq!(model.len(), 24),
            }
        }
    }
    for ((tag, key), value) in model {
        assert_eq!(chart.seek(&Name { tag, key }), Some(&value));
    }
}

#[derive(Default)]
struct Odd(u64);

impl hash::Hasher for Odd {
    fn write(&mut self, bytes: &[u8]) {
        self.0 = bytes.iter().map(|byte| u64::from(*byte)).sum();
    }

    fn finish(&self) -> u64 {
        self.0 & 1
    }
}

#[test]
fn permits() {
    use o3::data::map::Counts;
    use std::{hash::BuildHasherDefault, num::NonZeroU32};

    let most = NonZeroU32::new(3).expect("three");
    let rows = range::Fitted::fixed::<5>();
    let salt = BuildHasherDefault::<Odd>::default();
    let mut counts = Counts::new(salt, rows, most).expect("cells");
    let mut held = Vec::new();
    let mut model = collections::HashMap::<u64, u32>::new();
    let mut dice = common::Dice::default();
    for _ in 0..100_000 {
        let seed = dice.word();
        let key = seed >> 61;
        if seed >> 33 & 3 != 0 {
            let is_free = match model.get(&key) {
                Some(live) => *live < 3,
                None => model.len() < 5,
            };
            let permit = counts.take(key);
            assert_eq!(permit.is_ok(), is_free);
            if let Ok(permit) = permit {
                *model.entry(key).or_default() += 1;
                held.push((key, permit));
            }
        } else if !held.is_empty() {
            let (key, permit) = held.swap_remove((seed >> 40) as usize % held.len());
            drop(permit);
            let live = model.get_mut(&key).expect("held");
            *live -= 1;
            if *live == 0 {
                model.remove(&key);
            }
        }
    }
    drop(counts);
    drop(held);
}
