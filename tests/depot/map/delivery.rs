use std::{
    cell::{Ref, RefCell},
    num::NonZero,
};

use o3::{
    base::num::Generation,
    depot::{
        arena::slab::external::Key,
        array::Index,
        capacity::{Count, Reason},
        map::keyed::{Buckets, Grouped},
    },
};

#[test]
fn delivery_lanes() {
    let mut rows = Buckets::<u32, Generation<1>, (), 12, 1, 0, ()>::empty();
    let ready = Index::at::<0>();
    let flight = Index::at::<11>();
    let floor = NonZero::<u32>::MIN;
    rows.try_grow(Count::new(2), 4, floor)
        .expect("initial")
        .expect("allocate")
        .commit();
    let first = rows
        .vacant(())
        .expect("first")
        .insert(10, Some(ready))
        .view()
        .key();
    let second = rows
        .vacant(())
        .expect("second")
        .insert(20, Some(ready))
        .view()
        .key();
    rows.arm((), ready);
    rows.try_grow(Count::new(1), 4, floor)
        .expect("grow")
        .expect("relocate")
        .commit();
    let back = rows.end::<true>((), ready).expect("tail");
    assert_eq!(back.key(), second);
    let previous = back.adjacent::<true>().expect("previous");
    assert_eq!(previous.key(), first);
    assert!(previous.adjacent::<true>().is_none());

    let Ok(mut front) = rows.end_mut::<false>((), ready) else {
        panic!("front")
    };
    *front.get_mut() += 1;
    front.transfer(flight);
    assert_eq!(rows.probe(()).expect("cursor").key(), second);
    rows.probe_mut(()).expect("remaining").advance();
    assert!(rows.probe(()).is_none());
    let Ok(ack) = rows.occupied(first) else {
        panic!("ack")
    };
    assert_eq!(*ack.view().get(), 11);
    ack.discard();
    let fresh = rows
        .vacant(())
        .expect("recycle")
        .insert(30, None)
        .view()
        .key();
    assert_eq!(fresh.index(), first.index());
    assert!(rows.occupied(first).is_err());
    let Ok(mut row) = rows.occupied(fresh) else {
        panic!("fresh")
    };
    row.transfer(flight);
    row.discard();
    assert_eq!(rows.available(), Count::new(2));
}

#[test]
fn delivery_split() {
    let mut rows = Buckets::<u16, Generation, (), 2, 3, 1>::try_new(4).expect("rows");
    let epoch = Index::at::<0>();
    let other = Index::at::<1>();
    let ready = Index::at::<0>();
    let flight = Index::at::<1>();
    let start = rows
        .vacant(epoch)
        .expect("start")
        .insert(40, Some(ready))
        .view()
        .key();
    let tail = rows
        .vacant(epoch)
        .expect("tail")
        .insert(10, Some(flight))
        .view()
        .key();
    let sibling = rows
        .vacant(other)
        .expect("other")
        .insert(7, Some(ready))
        .view()
        .key();
    rows.arm(other, ready);
    let Ok(split) = rows.head(epoch).expect("prefix").split() else {
        panic!("split")
    };
    let (mut prefix, suffix) = split.insert(15, ready);
    *prefix.get_mut() -= 15;
    prefix.transfer(flight);
    let Err(mut prefix) = prefix.split() else {
        panic!("full")
    };
    assert_eq!(prefix.view().key(), start);
    assert_eq!(*prefix.view().get(), 25);
    assert_eq!(prefix.detach(), Some(epoch));
    assert_eq!(prefix.detach(), None);
    let next = prefix.discard_next().expect("suffix");
    assert_eq!(next.view().key(), suffix);
    assert_eq!(next.discard_next().expect("tail").view().key(), tail);
    assert!(rows.get(suffix).is_none());
    rows.arm(epoch, flight);
    rows.clear(epoch);
    assert!(rows.probe(epoch).is_none());
    assert!(rows.get(tail).is_none());
    assert_eq!(rows.probe(other).expect("other cursor").key(), sibling);
    assert_eq!(rows.available(), Count::new(3));
}

#[test]
fn delivery_groups() {
    let mut groups = Grouped::<u16, u16, (), u8, u8>::new(3);
    groups
        .try_grow(Count::new(3), NonZero::<u32>::MIN)
        .expect("grow");
    let (parent, first) = groups.insert(1, 10).expect("group");
    groups.arm();
    let Ok(mut group) = groups.group(parent) else {
        panic!("group")
    };
    let second = group.push(20).expect("append").0;
    let (other, third) = groups.insert(2, 30).expect("next");
    let Ok(mut full) = groups.group(other) else {
        panic!("group")
    };
    assert_eq!(full.push(31), Err(31));
    let scan = groups.probe().expect("first").advance().expect("second");
    assert_eq!(scan.key(), second);
    let next = scan.advance().expect("next group");
    assert_eq!((next.parent(), *next.node()), (Err(2), 30));
    assert!(next.advance().is_none());
    let mut late = groups.select(second).expect("ack");
    assert!(!late.is_head());
    late.detach();
    groups.select(first).expect("loss").transfer::<false>();
    assert_eq!(groups.probe().expect("repair").key(), third);
    let mut single = groups.select(third).expect("full");
    assert_eq!(single.transfer::<false>().copied(), Some(2));
    assert!(groups.probe().is_none());
    assert_eq!(groups.first::<false>().expect("retry").key(), first);
    let mut sent = groups.select(first).expect("resend");
    sent.transfer::<true>();
    let acked = sent.discard_next().expect("ordered");
    assert_eq!(*acked.node(), 20);
    assert!(!acked.is_linked());
    assert!(acked.discard_next().is_none());
    assert!(groups.group(parent).is_err());
    assert!(groups.select(first).is_none());
    groups.group(other).ok().expect("cancel").cancel();
    let (reuse, last) = groups.insert(3, 40).expect("reuse");
    assert_ne!(reuse, parent);
    groups.arm();
    let mut reclaim = groups.reclaim().expect("reclaim");
    assert_eq!(reclaim.push(50), Err(50));
    let old = reclaim.first();
    assert_eq!(*old.node(), 30);
    assert!(old.discard_next().is_none());
    assert!(groups.reclaim().is_none());
    groups.group(reuse).ok().expect("one").cancel();
    assert!(groups.probe().is_none());
    assert!(groups.select(last).is_none());
    assert_eq!(groups.node_room(), 3);
}

#[test]
fn compact_growth() {
    type Rows<'a> = Buckets<Ref<'a, ()>, Generation<1>, (), 1, 1, 0, ()>;
    let kept = RefCell::new(());
    let freed = RefCell::new(());
    let three = Count::new(3);
    let floor = NonZero::<u32>::MIN;
    let mut groups = Rows::try_new(2).expect("initial");
    let mut nodes = Rows::empty();
    let _ = groups.vacant(()).expect("abandon");
    let live = groups
        .vacant(())
        .expect("first")
        .insert(kept.borrow(), None)
        .view()
        .key();
    let hole = groups
        .vacant(())
        .expect("second")
        .insert(freed.borrow(), None);
    let old = hole.view().key();
    hole.discard();
    assert!(freed.try_borrow_mut().is_ok());
    let pending = groups
        .try_grow(three, 4, floor)
        .expect("room")
        .expect("block");
    assert!(matches!(nodes.try_grow(three, 2, floor), Err(Reason::Full)));
    drop(pending);
    assert_eq!(groups.capacity(), Count::new(2));
    assert_eq!(nodes.capacity(), Count::EMPTY);
    let pending = groups
        .try_grow(three, 4, floor)
        .expect("retry")
        .expect("groups");
    let ready = nodes
        .try_grow(three, 3, floor)
        .expect("retry")
        .expect("nodes");
    pending.commit();
    ready.commit();
    assert_eq!(groups.available(), three);
    assert_eq!(nodes.available(), three);
    assert!(matches!(nodes.try_grow(three, 2, floor), Err(Reason::Full)));
    assert!(nodes.try_grow(three, 3, floor).expect("room").is_none());
    assert_eq!(groups.get(live).expect("relocated").key(), live);
    assert!(groups.get(Key::new(u32::MAX, live.generation())).is_none());
    let hole = groups
        .vacant(())
        .expect("hole")
        .insert(freed.borrow(), None);
    let last = hole.view().key();
    assert_eq!(last.index(), old.index());
    assert!(groups.occupied(old).is_err());
    groups.occupied(last).ok().expect("reused").discard();
    assert!(freed.try_borrow_mut().is_ok());
    assert!(groups.get(last).is_none());
    assert_eq!(groups.available(), Count::new(2));
    let next = groups
        .vacant(())
        .expect("virgin")
        .insert(freed.borrow(), None);
    assert_ne!(next.view().key().index(), last.index());
    assert!(kept.try_borrow_mut().is_err());
    drop(groups);
    assert!(kept.try_borrow_mut().is_ok());
}
