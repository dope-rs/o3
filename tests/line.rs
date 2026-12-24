use o3::data::line;

const ROWS: u32 = 3;

#[derive(Clone, Default, Eq, Hash, PartialEq)]
struct Want {
    near: Vec<u32>,
    side: Vec<u32>,
    far: Vec<u32>,
    free: Vec<u32>,
}

struct Real {
    rows: line::Rows<u32, 2>,
    near: line::Line<u32, 0>,
    side: line::Line<u32, 0>,
    far: line::Line<u32, 1>,
    free: line::Stack<u32, 0>,
}

impl Real {
    fn new() -> Self {
        let mut rows = line::Rows::BLANK;
        rows.reserve(ROWS as usize);
        for n in 0..ROWS {
            assert_eq!(rows.room().expect("room").push(n).number(), n);
        }
        Self {
            rows,
            near: line::Line::BLANK,
            side: line::Line::BLANK,
            far: line::Line::BLANK,
            free: line::Stack::BLANK,
        }
    }

    fn step(&mut self, want: &mut Want, work: u32) {
        let (n, kind) = (work % ROWS, work / ROWS);
        let is_else = match kind {
            2 | 7 | 9 | 11 => want.side.contains(&n),
            10 => want.near.contains(&n),
            _ => false,
        };
        if is_else {
            return;
        }
        let Self {
            rows,
            near,
            side,
            far,
            free,
        } = self;
        drop(free.room(rows).expect("unused"));
        let at = rows.key(n).expect("row");
        let near_new = {
            let mut held = want.near.iter().chain(&want.side).chain(&want.free);
            held.all(|at| *at != n).then_some(n)
        };
        let far_new = (!want.far.contains(&n)).then_some(n);
        let pair = |(at, own): (line::Key<u32>, &mut u32)| {
            assert_eq!(at.number(), *own);
            *own
        };
        let (got, want) = match kind {
            0 => {
                want.near.extend(near_new);
                (near.push_back(rows, at).copied(), near_new)
            }
            1 => {
                want.near.splice(..0, near_new);
                (near.push_front(rows, at).copied(), near_new)
            }
            2 => (near.remove(rows, at).copied(), strike(&mut want.near, n)),
            3 => {
                want.free.extend(near_new);
                (free.push(rows, at).copied(), near_new)
            }
            4 => {
                want.far.extend(far_new);
                (far.push_back(rows, at).copied(), far_new)
            }
            5 => (far.remove(rows, at).copied(), strike(&mut want.far, n)),
            6 => {
                let first = want.near.first().copied();
                want.near.retain(|at| Some(*at) != first);
                (near.pop_front(rows).map(pair), first)
            }
            7 => {
                let gone = strike(&mut want.near, n);
                want.free.extend(gone);
                (free.take(near, rows, at).copied(), gone)
            }
            8 => (free.pop(rows).map(pair), want.free.pop()),
            9 => {
                let gone = strike(&mut want.near, n);
                want.side.extend(gone);
                (side.take(near, rows, at).copied(), gone)
            }
            10 => {
                let gone = strike(&mut want.side, n);
                want.near.extend(gone);
                (near.take(side, rows, at).copied(), gone)
            }
            _ => {
                let gone = strike(&mut want.near, n);
                want.near.extend(gone);
                (near.renew(rows, at).copied(), gone)
            }
        };
        assert_eq!(got, want);
    }

    fn list<const I: usize>(&mut self, name: impl Fn(&Self) -> &line::Line<u32, I>) -> Vec<u32> {
        let mut list = Vec::new();
        for (at, own) in name(self).iter(&self.rows) {
            assert_eq!((at.number(), self.rows[at]), (*own, *own));
            list.push(*own);
        }
        let held = name(self);
        let ends = [held.front(), held.back()].map(|at| at.map(line::Key::number));
        assert_eq!(ends, [list.first().copied(), list.last().copied()]);
        assert_eq!(held.len() as usize, list.len());
        assert_eq!(held.is_empty(), list.is_empty());
        list
    }

    fn found<const I: usize>(&mut self, held: &[u32]) {
        for n in 0..ROWS {
            let want = held.contains(&n).then_some(n);
            let at = self.rows.key(n).expect("row");
            assert_eq!(self.rows.linked::<I>(at).copied(), want);
            let found = self.rows.find::<I>(n);
            assert!(found.is_none_or(|(found, own)| found == at && *own == n));
            assert_eq!(self.rows.find::<I>(n).is_some(), want.is_some());
        }
        assert!(self.rows.find::<I>(ROWS).is_none() && self.rows.find::<I>(u32::MAX).is_none());
    }
}

fn strike(list: &mut Vec<u32>, n: u32) -> Option<u32> {
    let at = list.iter().position(|at| *at == n)?;
    Some(list.remove(at))
}

#[test]
fn ways() {
    use std::collections::HashSet;
    let mut seen = HashSet::from([Want::default()]);
    let mut paths = vec![Vec::new()];
    while let Some(path) = paths.pop() {
        for work in 0..12 * ROWS {
            let (mut real, mut want) = (Real::new(), Want::default());
            for before in path.iter().chain([&work]) {
                real.step(&mut want, *before);
            }
            if seen.insert(want.clone()) {
                assert_eq!(real.list(|real| &real.near), want.near);
                assert_eq!(real.list(|real| &real.side), want.side);
                assert_eq!(real.list(|real| &real.far), want.far);
                real.found::<0>(&[want.near, want.side].concat());
                real.found::<1>(&want.far);
                let mut path = path.clone();
                path.push(work);
                paths.push(path);
            }
        }
    }
    let near = [1, 3 * 3, 3 * 2 * 6, 3 * 2 * 10].iter().sum::<usize>();
    assert_eq!(seen.len(), near * 16);
}

#[test]
fn keys() {
    let mut rows = line::Rows::<_, 1>::BLANK;
    let mut both = line::Line::<_, 0>::BLANK;
    let first = rows.room().expect("room").push("a");
    let second = rows.room().expect("room").push("b");
    assert!(first == rows.key(0).expect("first") && first != second);
    assert!(rows.key(2).is_none() && rows.key(u32::MAX).is_none());
    rows[second] = "c";
    for (at, own) in rows.iter_mut() {
        assert_eq!(at == first, *own == "a");
    }
    assert!(
        rows.iter()
            .map(|(at, own)| (at.number(), *own))
            .eq([(0, "a"), (1, "c")])
    );
    assert!(both.push_back(&mut rows, second).is_some());
    assert!(both.push_front(&mut rows, first).is_some());
    let mut walk = both.walk(&mut rows);
    for (want, more) in [(first, "one"), (second, "two")] {
        let (at, own) = walk.step().expect("a row");
        assert!(at == want);
        *own = more;
    }
    assert!(walk.step().is_none() && walk.step().is_none());
    let text: String = both.iter(&rows).map(|(_at, own)| *own).collect();
    assert_eq!(text, "onetwo");
    assert_eq!(size_of::<Option<line::Key<String>>>(), 4);
    assert_eq!(size_of::<line::Rows<u32, 1>>(), 24);
}

#[test]
fn room() {
    let mut rows = line::Rows::<_, 1>::BLANK;
    let mut free = line::Stack::<_, 0>::BLANK;
    let mut held = Vec::new();
    for n in 0..100 {
        held.push(free.room(&mut rows).expect("room").push(n));
    }
    assert!(held.iter().map(|at| at.number()).eq(0..100));
    for at in [held[7], held[3]] {
        assert!(free.push(&mut rows, at).is_some());
    }
    drop(free.room(&mut rows).expect("unused"));
    for (at, n) in [(3, 200), (7, 201), (100, 202)] {
        let key = free.room(&mut rows).expect("room").push(n);
        assert_eq!((key.number(), rows[key]), (at, n));
        assert!(rows.linked::<0>(key).is_none());
    }
}

#[test]
fn drops() {
    use std::rc::Rc;
    let item = Rc::new(());
    let mut rows = line::Rows::<_, 1>::BLANK;
    let mut free = line::Stack::<_, 0>::BLANK;
    for _ in 0..3 {
        rows.room().expect("room").push(item.clone());
    }
    let at = rows.key(1).expect("second");
    free.push(&mut rows, at).expect("in no line");
    assert_eq!(Rc::strong_count(&item), 4);
    free.room(&mut rows).expect("room").push(item.clone());
    assert_eq!(Rc::strong_count(&item), 4);
    drop(rows);
    assert_eq!(Rc::strong_count(&item), 1);
}
