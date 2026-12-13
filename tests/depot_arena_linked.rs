pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, collections::VecDeque, mem};

use common::{
    Counted,
    alloc::system::Tracker,
    depot::{
        arena::{
            Tag,
            linked::{Branded, NONE, Slots},
        },
        model::Random,
    },
};
use o3::depot::{
    self,
    arena::linked::{fifo::ends, head, raw::Cursor},
    capacity::Count,
    raw::{Arena, Proof},
};

#[test]
fn keeps_affine_chains() {
    let links = [const { Cell::new(NONE) }; 8];
    let queue = ends::Cell::empty();
    let mut first = ends::Exclusive::empty();

    // SAFETY: both indices are detached in these links, and first starts empty.
    unsafe {
        Slots(&links).push_back(&mut first, 1);
        Slots(&links).push_back(&mut first, 2);
    }
    assert_eq!(first.head(), Some(1));

    let previous = queue.back();
    assert_eq!(previous, None);
    drop(first);
    unsafe {
        ends::Cell::append(depot::raw::Proof::join(&queue, 1, 2, previous));
    }

    unsafe {
        let head = queue.head();
        links[0].set(head.unwrap_or(NONE));
        ends::Cell::push_front(depot::raw::Proof::insert(&queue, 0, head));
        let tail = queue.back();
        links[3].set(NONE);
        links[tail.expect("existing queue tail") as usize].set(3);
        ends::Cell::push_back(depot::raw::Proof::insert(&queue, 3, tail));
    }

    let mut current = queue.front();
    for expected in 0..4 {
        let front = current.expect("linked");
        assert_eq!(front.get(), expected);
        current = unsafe { Slots(&links).advance(front) };
    }
    assert!(current.is_none());
    assert!(queue.front().is_none());
}

#[test]
fn matches_fifo_churn() {
    const CAPACITY: usize = 32;
    let links = [const { Cell::new(NONE) }; CAPACITY];
    let queue = ends::Cell::empty();
    let mut model = VecDeque::new();
    let mut free = (0..CAPACITY as u32).rev().collect::<Vec<_>>();
    let mut rng = Random::<u32, 13, 17, 5>::try_new(0x9e37_79b9_u32).expect("shifts");

    for turn in 0..20_000 {
        let seed = rng.advance();
        match seed % 5 {
            0 if !free.is_empty() => {
                let index = (free.pop()).expect("nonempty free set");
                unsafe {
                    let head = queue.head();
                    links[index as usize].set(head.unwrap_or(NONE));
                    ends::Cell::push_front(depot::raw::Proof::insert(&queue, index, head));
                }
                model.push_front(index);
            }
            1 | 2 if !free.is_empty() => {
                let mut chain = ends::Exclusive::empty();
                let count = free.len().min((seed as usize % 4) + 1);
                for _ in 0..count {
                    let index = (free.pop()).expect("nonempty free set");
                    // SAFETY: free supplies detached slots in the same links as chain.
                    unsafe { Slots(&links).push_back(&mut chain, index) };
                    model.push_back(index);
                }
                let head = chain.head().expect("nonempty source");
                let tail = chain.back().unwrap_or(NONE);
                drop(chain);
                let previous = queue.back();
                if let Some(tail) = previous {
                    links[tail as usize].set(head);
                }
                unsafe {
                    ends::Cell::append(depot::raw::Proof::join(&queue, head, tail, previous));
                }
            }
            3 => {
                let actual = queue.front().map(|front| {
                    let index = front.get();
                    let _ = unsafe { Slots(&links).advance(front) };
                    index
                });
                let wanted = model.pop_front();
                assert_eq!(actual, wanted, "turn {turn}");
                if let Some(index) = actual {
                    free.push(index);
                }
            }
            _ => {
                let mut next = queue.front();
                while let Some(front) = next {
                    let index = front.get();
                    next = unsafe { Slots(&links).advance(front) };
                    assert_eq!(Some(index), model.pop_front(), "turn {turn}");
                    free.push(index);
                }
            }
        }
        assert_eq!(queue.head(), model.front().copied(), "turn {turn}");
        assert_eq!(queue.back(), model.back().copied(), "turn {turn}");
    }
}

#[test]
fn retains_appended_front() {
    Slots::appended(0_u32, 1);
}

#[test]
fn keeps_branded_layout() {
    type Slot = Branded<'static, 7>;
    assert_eq!(size_of::<Slot>(), size_of::<u32>());
    assert_eq!(size_of::<ends::Cell<Slot>>(), 2 * size_of::<u32>());
    Slots::appended(
        Slot::try_new(1).expect("first"),
        Slot::try_new(6).expect("last"),
    );
}

#[test]
fn skips_forgotten_vacancy() {
    let drops = Cell::new(Some(0));
    let nodes = Arena::<_, Tag>::try_new(2).expect("two slots");
    let live = [(); 2].map(|()| nodes.vacant().expect("slot").insert(Counted(&drops)));
    drop(live);
    assert_eq!(drops.get(), Some(2));
    mem::forget(nodes.vacant().expect("recycled"));
    drop(nodes);
    assert_eq!(drops.get(), Some(2));
}

#[test]
fn allocation_is_exact() {
    const CAPACITY: usize = 257;
    const BYTES: usize = CAPACITY * 24;
    let (pool, delta) = Tracker::measure(|| Arena::<(u64, u64), Tag>::try_new(CAPACITY));
    let pool = pool.expect("linked allocation");
    assert_eq!(delta, [1, BYTES, 0, 0]);
    let mut head = head::List::new();
    Tracker::assert_idle(|| unsafe {
        let mut cursor = Arena::cursor(Proof::same(&pool, &mut head));
        for key in 0..CAPACITY as u64 {
            let mut reserve = pool.try_reserve(Count::new(1)).expect("one slot");
            Cursor::insert_from(
                Proof::same(&mut cursor, Proof::available(&mut reserve)),
                (key, key),
            );
        }
        for key in 0..CAPACITY as u64 {
            assert_eq!(
                Arena::pop_front(Proof::same(&pool, &mut head)),
                Some((key, key))
            );
        }
        assert!(Arena::pop_front(Proof::same(&pool, &mut head)).is_none());
    });
    let ((), delta) = Tracker::measure(move || assert_eq!(pool.available(), CAPACITY));
    assert_eq!(delta, [0, 0, 1, BYTES]);
}

#[test]
fn drops_live_payloads() {
    let counts = [const { Cell::new(Some(0)) }; 3];
    let pool = Arena::<_, Tag>::try_new(3).expect("three slots");
    let mut head = head::List::new();
    let mut reserve = pool.try_reserve(Count::new(3)).expect("three slots");
    for (index, count) in counts.iter().enumerate() {
        unsafe {
            let mut cursor = Arena::cursor(Proof::same(&pool, &mut head));
            Cursor::insert_from(
                Proof::same(&mut cursor, Proof::available(&mut reserve)),
                (index, Counted(count)),
            );
        }
    }
    drop(reserve);
    assert_eq!(pool.available(), 0);
    let nodes = Arena::iter(unsafe { Proof::same(&pool, &head) });
    assert!(nodes.map(|node| node.0).eq([2, 1, 0]));
    drop(pool);
    assert_eq!(counts.each_ref().map(Cell::get), [Some(1); 3]);
}

#[test]
fn reuses_sorted_slots() {
    let pool = Arena::<(u64, Box<u64>), Tag>::try_new(3).expect("three slots");
    let mut head = head::List::new();
    for (keys, first) in [(&[10, 30, 20][..], 10), (&[5][..], 5)] {
        for &key in keys {
            let mut cursor = Arena::cursor(unsafe { Proof::same(&pool, &mut head) });
            while cursor.current().is_some_and(|node| node.0 < key) {
                cursor.advance();
            }
            let mut reserve = pool.try_reserve(Count::new(1)).expect("one slot");
            let credit = unsafe { Proof::same(&mut cursor, Proof::available(&mut reserve)) };
            Cursor::insert_from(credit, (key, Box::new(key)));
        }
        assert_eq!(pool.available(), 0);
        let entries = Arena::iter(unsafe { Proof::same(&pool, &head) });
        assert!(
            entries
                .map(|(id, v)| (*id, **v))
                .eq([(first, first), (20, 20), (30, 30)])
        );
        if first == 10 {
            let node = Arena::pop_front(unsafe { Proof::same(&pool, &mut head) });
            assert_eq!(node.map(|(key, v)| (key, *v)), Some((10, 10)));
            assert_eq!(pool.available(), 1);
        }
    }
}

#[test]
fn fixed_keeps_owner() {
    use common::depot::arena::linked::{Counts, Data, FixedNode};
    use o3::depot::{arena::linked::Fixed, array::copy};

    let counts = Counts::default();
    let mut owner = Fixed::<FixedNode, Data>::try_new(Count::new(3)).expect("three slots");
    Tracker::assert_idle(|| {
        assert!(matches!(
            Fixed::<FixedNode, Data>::try_new(Count::new(1 << 16)),
            Err(o3::alloc::Error::Overflow)
        ));
        assert_eq!(counts.get(), (0, 0));

        let mut inputs = copy::Vec::from([(1, &counts), (2, &counts), (3, &counts), (0, &counts)]);
        let _ = inputs.pop();
        let mut batch = owner.reserve(&inputs).expect("complete reservation");
        let (first, node) = batch.take().expect("first publication");
        assert_eq!((first.get(), node.head.value), (1, 1));
        drop(batch);
        assert_eq!(counts.get(), (3, 0));

        let mut inputs = copy::Vec::from([(4, &counts), (5, &counts), (0, &counts)]);
        let _ = inputs.pop();
        let mut batch = owner.reserve(&inputs).expect("unused slots returned");
        let (third, node) = batch.take().expect("last refunded slot");
        assert_eq!((third.get(), node.head.value), (3, 4));
        let (second, node) = batch.take().expect("first refunded slot");
        assert_eq!((second.get(), node.head.value), (2, 5));
        assert!(batch.take().is_none());
        assert_eq!(
            batch
                .get_mut(first)
                .expect("retained publication")
                .head
                .value,
            1
        );
        drop(batch);
        assert_eq!(counts.get(), (3, 2));
        assert!(owner.pair_mut([first, first]).is_none());
        let [left, right] = owner.pair_mut([third, first]).expect("distinct live slots");
        assert_eq!((left.head.value, right.head.value), (4, 1));

        assert!(owner.remove(first).is_some());
        assert!(owner.pair_mut([third, first]).is_none());
        assert!(owner.get(first).is_none());
        assert!(owner.remove(first).is_none());
        assert!(
            owner
                .reserve::<2, _>(&copy::Vec::from([(6, &counts); 2]))
                .is_none()
        );
        assert_eq!(counts.get(), (3, 2));
        let mut batch = owner
            .reserve::<1, _>(&copy::Vec::from([(7, &counts)]))
            .expect("failed reservation retained the free tail");
        let (index, node) = batch.take().expect("reused first");
        assert_eq!((index, node.head.value), (first, 7));
        drop(batch);
        assert_eq!(counts.get(), (3, 3));
    });

    let one = copy::Vec::<_, 1>::from_one((0, &counts));
    let mut empty = Fixed::<FixedNode, Data>::try_new(Count::new(0)).expect("empty pool");
    assert!(
        empty
            .reserve(&copy::Vec::<(u32, &Counts), 1>::new())
            .is_some()
    );
    assert!(empty.reserve(&one).is_none());

    let mut mixed = Fixed::<FixedNode, Data>::try_new(Count::new(2)).expect("two slots");
    let first = mixed
        .reserve(&one)
        .expect("one reservation")
        .take()
        .expect("first slot")
        .0;
    assert!(mixed.remove(first).is_some());
    let fills = Counts::default();
    let mut batch = mixed
        .reserve(&copy::Vec::from([(1, &fills), (2, &fills)]))
        .expect("recycled and fresh");
    assert_eq!(batch.take().expect("recycled slot").0, first);
    assert_eq!(batch.take().expect("fresh slot").0.get(), 2);
    assert_eq!(fills.get(), (1, 1));

    let mut full = Fixed::<FixedNode, Data>::try_new(Count::new(u32::from(u16::MAX)))
        .expect("full index domain");
    for _ in 1..u16::MAX {
        assert!(full.reserve(&one).expect("available slot").take().is_some());
    }
    let last = full
        .reserve(&one)
        .expect("last reservation")
        .take()
        .expect("last slot")
        .0;
    assert_eq!(last.get(), u16::MAX);
    assert!(full.reserve(&one).is_none());
    assert!(full.remove(last).is_some());
    let again = full
        .reserve(&one)
        .expect("last slot returned")
        .take()
        .expect("last slot reused")
        .0;
    assert_eq!(again, last);
}
