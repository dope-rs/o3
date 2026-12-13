pub mod common;

use std::{cell::Cell, marker::PhantomPinned, ptr};

use common::Counted;
use o3::{
    base::{Either, cell::region::Seed},
    depot::{
        arena::pool::recycle::{Slots, Storage, Ticket},
        capacity::Count,
    },
};

type Metadata = (Cell<u8>, PhantomPinned);

#[test]
fn pins_resident() {
    let drops = Cell::new(Some(0));
    let count = Count::new(1);
    let entries = Slots::<Metadata>::try_new(count).expect("slots");
    Seed::scope(&mut (), |seed, _| {
        let (seed, fixed) = seed.split();
        let (seed, pooled) = seed.split();
        let (seed, full) = seed.split();
        let (mut arena, mut homes) =
            Storage::<_, Metadata, _>::try_fixed(count, fixed).expect("fixed");
        let mut home = homes.next().expect("one home");
        assert!(homes.next().is_none());
        let metadata = ptr::from_ref(home.pin(&mut arena).as_ref().get_ref());
        let staged = home.stage(&mut arena, Counted(&drops));
        let first = ptr::from_ref(staged.get(&arena));
        let mut live = staged.publish(&arena, Counted(&drops));
        for turn in 0..2 {
            let (pinned, source) = live.parts(&arena);
            assert_eq!(metadata, ptr::from_ref(pinned.as_ref().get_ref()));
            assert_eq!(first, ptr::from_ref(&source.0));
            assert_eq!(pinned.0.replace(turn + 1), turn);
        }
        let (home, retired) = live.retire(&arena);
        assert_eq!(first, ptr::from_ref(&retired.0));
        assert_eq!(drops.get(), Some(0));
        drop(retired);
        assert_eq!(drops.get(), Some(2));
        let home = home.stage(&mut arena, Counted(&drops)).clear(&arena);
        assert_eq!(drops.get(), Some(3));
        assert_eq!(home.view(&arena).0.get(), 2);

        let mut arena = Storage::<_, Metadata, _>::try_new(count, pooled).expect("pooled");
        let Storage::Pooled(stock) = &arena else {
            unreachable!()
        };
        let home = stock.take().expect("first");
        assert!(stock.take().is_none());
        let live = home.insert(&mut arena, (Counted(&drops), 41));
        let (home, source) = live.retire(&arena);
        let Storage::Pooled(stock) = &arena else {
            unreachable!()
        };
        stock.recycle(home);
        let home = stock.take().expect("reissued");
        assert_eq!(source.1, 41);
        drop(source);
        let staged = home.stage(&mut arena, Counted(&drops));
        let (home, rejected) = staged.reject(&arena);
        let Storage::Pooled(stock) = &arena else {
            unreachable!()
        };
        stock.recycle(home);
        drop(rejected);
        assert_eq!(drops.get(), Some(5));

        let (mut arena, mut tickets) =
            Storage::<_, Metadata, ()>::try_full(count, full).expect("full");
        let mut slot = Either::Left(tickets.next().expect("one ticket"));
        assert!(tickets.next().is_none());
        let (pin, fresh) = Ticket::bind_mut(&mut slot, &mut arena);
        assert!(fresh);
        pin.0.set(7);
        assert!(!Ticket::bind_mut(&mut slot, &mut arena).1);
        let (Storage::Full(stock), Either::Right(home)) = (&arena, slot) else {
            unreachable!()
        };
        let rebound = stock.recycle(home).bind(&arena);
        assert_eq!(rebound.view(&arena).0.get(), 7);
        let _ticket = stock.recycle(rebound);

        let stock = entries.bind(seed);
        let mut home = stock.take().expect("entry");
        stock.pin(&mut home).0.set(13);
        assert_eq!(stock.view(&home).0.get(), 13);
        stock.recycle(home);
    });
}
