use o3::depot::{
    queue::{
        links::{self, raw::Detached},
        resident::raw::View,
    },
    raw::{Entry, Hooks as _, Links, Node, Proof},
};
use std::pin::pin;

#[test]
fn pop_pinned_head() {
    let first = pin!(Entry::new(1));
    let last = pin!(Entry::new(2));
    let left = pin!(Entry::new(3));
    let right = pin!(Entry::new(4));
    let mut links = Links::new();
    unsafe {
        for entry in [first.as_ref(), left.as_ref(), right.as_ref(), last.as_ref()] {
            links.push_back(entry);
        }
        links.remove::<false>(left.as_ref());
        links.remove::<false>(right.as_ref());
    }
    assert_eq!(*links.head().expect("head").get().value(), 1);
    assert_eq!(*links.head().expect("retained").remove().value(), 1);
    assert_eq!(*links.pop_front().expect("successor").value(), 2);
    assert!(links.head().is_none());

    unsafe {
        links.push_back(first.as_ref());
        links.push_back(last.as_ref());
        assert_eq!(*links.pop_front().expect("first").value(), 1);
        links.remove::<false>(last.as_ref());
        assert!(links.is_empty());
        links.push_back(first.as_ref());
        assert_eq!(*links.pop_front().expect("reused").value(), 1);
        links.push_back(last.as_ref());
        links.push_back(first.as_ref());
        links.remove::<false>(first.as_ref());
    }
    assert_eq!(*links.pop_front().expect("only").value(), 2);
    assert!(links.pop_front().is_none());
}

#[test]
fn wait_registration() {
    use links::wait::{Change, Endpoint, Fifo, Slot, Waiter};
    use o3::mem::quota::{Admission, Ledger};

    let queue = Fifo::new(2);
    let slot = Slot::new();
    let mut credit = Ledger::<()>::new(0);
    let first = pin!(Waiter::new());
    let first = first.as_ref();
    let other = pin!(Waiter::new());
    let other = other.as_ref();
    assert_eq!(queue.try_register(first, 1), Ok(Change::Fresh));
    assert_eq!(slot.try_register(other, 2), Ok(Change::Fresh));
    assert_eq!(slot.try_register(first, 3), Err(3));
    assert!(queue.contains(&first));
    assert!(matches!(queue.try_pop(&credit), Admission::Exhausted));
    {
        let tail = pin!(Waiter::new());
        assert_eq!(queue.try_register(tail.as_ref(), 4), Ok(Change::Fresh));
        assert_eq!(queue.try_register(other, 6), Err(6));
    }
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.try_register(other, 8), Ok(Change::Moved(2)));
    assert!(slot.is_empty());
    assert_eq!(queue.try_register(first, 5), Ok(Change::Present(1)));
    assert_eq!(queue.len(), 2);
    assert_eq!(first.rearm(7), Some(1));
    credit.reset(2);
    assert!(matches!(slot.try_pop(&credit), Admission::Empty));
    assert!(matches!(queue.try_pop(&credit), Admission::Item(7)));
    assert_eq!(first.current(), None);
    assert_eq!(queue.pop(), Some(8));
    assert_eq!(other.rearm(9), None);
    assert_eq!(queue.try_register(first, 10), Ok(Change::Fresh));
    assert_eq!(slot.try_register(first, 11), Ok(Change::Moved(10)));
    assert!(queue.is_empty());
    assert!(matches!(slot.try_pop(&credit), Admission::Item(11)));
    assert_eq!(credit.remaining(), 0);
    assert_eq!(slot.try_register(first, 12), Ok(Change::Fresh));
    assert_eq!(slot.pop(), Some(12));
    assert_eq!(first.current(), None);
    assert_eq!(slot.try_register(other, 13), Ok(Change::Fresh));
    other.unregister();
    assert!(slot.is_empty());
}

#[test]
fn excludes_end() {
    let end = u32::MAX;
    let mut tail = links::Index::positions(end - 1..end);
    let last = tail.next().expect("last index");
    assert_eq!(last.position(), std::num::NonZero::<u32>::MAX);
    assert_eq!(links::Index::try_new((end - 1) as usize), Some(last));
    assert_eq!(tail.next(), None);
    assert_eq!(links::Index::positions(end..end).next(), None);
    assert_eq!(links::Index::try_new(end as usize), None);
    if let Some(wider) = (end as usize).checked_add(1) {
        assert_eq!(links::Index::try_new(wider), None);
    }
}

#[test]
fn ring_progress() {
    let keys = [0, 1, 2].map(|index| links::Index::try_new(index).expect("ring index"));
    let [first, second, third] = keys;
    for (count, removed, survivor) in [(2, first, second), (2, second, first), (3, third, second)] {
        let nodes = keys.map(|index| Node::vacant((), index, None));
        let hooks = &nodes[..count];
        let ring = links::raw::Cycle::new();
        unsafe {
            for (index, node) in keys.into_iter().zip(hooks) {
                ring.push(hooks, Detached::new(node.hook(), index));
            }
            assert_eq!(ring.first(), Some(first));
            if count == 2 {
                assert_eq!(ring.advance(hooks, first), second);
            } else {
                ring.unlink::<true, 0>(hooks, first);
                assert_eq!(hooks[1].hook().next_index(), Some(third));
                assert_eq!(hooks[2].hook().prev_index(), Some(second));
            }
        }
        assert_eq!(ring.first(), Some(second));
        let old = View::new(unsafe { Proof::initialized((hooks, removed)) });
        let only = View::new(unsafe { Proof::initialized((hooks, survivor)) });
        assert!(old.try_unpark().is_none());
        unsafe { ring.unlink::<false, 0>(hooks, removed) };
        assert_eq!(ring.first(), Some(survivor));
        assert_eq!(only.hook().prev_index(), None);
        assert_eq!(only.hook().next_index(), None);
        assert!(!only.hook().is_vacant(survivor.get()));
        assert!(only.hook().is_linked(survivor.get()));
        assert!(only.try_unpark().is_none());
        assert!(old.hook().is_vacant(removed.get()));
        assert_eq!(unsafe { ring.advance(hooks, survivor) }, survivor);
        assert_eq!(ring.first(), Some(survivor));
        unsafe { ring.unlink::<true, 0>(hooks, survivor) };
        assert!(ring.is_empty());
        assert!(only.hook().is_vacant(survivor.get()));
    }
}

#[test]
fn retains_nonempty_head() {
    let keys = [0, 1, 2].map(|index| links::Index::try_new(index).expect("list index"));
    let hooks = keys.map(|index| Node::vacant((), index, None));
    let list = links::raw::List::new();
    let [tail, middle, head] = hooks.each_ref().map(Node::hook);
    for (index, hook) in keys.into_iter().zip([tail, middle, head]) {
        unsafe { hooks.link_raw(&list, index, hook) };
    }
    assert!(!list.is_empty());
    assert_eq!(unsafe { list.front_key() }, keys[2]);
    let adjacent = (middle.prev_index(), middle.next_index());
    unsafe { hooks.unlink_raw(&list, middle) };
    assert_eq!((middle.prev_index(), middle.next_index()), adjacent);
    assert_eq!(head.next_index(), Some(keys[0]));
    assert_eq!(tail.prev_index(), Some(keys[2]));
    unsafe { hooks.unlink_raw(&list, head) };
    assert!(!list.is_empty());
    assert_eq!(unsafe { list.front_key() }, keys[0]);
    unsafe {
        hooks.link_raw(&list, keys[1], middle);
        hooks.unlink_raw(&list, tail);
    }
    assert!(!list.is_empty());
    assert_eq!(unsafe { list.front_key() }, keys[1]);
    assert_eq!(middle.next_index(), None);
    unsafe { hooks.unlink_raw(&list, middle) };
    assert!(list.is_empty());
}

#[test]
fn transfers_detached_hook() {
    let keys = [0, 1].map(|index| links::Index::try_new(index).expect("chain index"));
    let [first, last] = keys;
    let hooks = keys.map(|key| Node::vacant((), key, None));
    let chain = links::raw::Chain::<()>::new();
    unsafe {
        hooks.chain_push(&chain, first);
        hooks.detach::<false>(&chain, first).park();
    }
    let view = View::new(unsafe { Proof::initialized((hooks.as_slice(), first)) });
    let detached = view.try_unpark().expect("parked");
    assert!(view.try_unpark().is_none());
    detached.idle();
    assert!(view.hook().is_vacant(first.get()));

    let source = links::raw::Chain::<u32>::new();
    let target = links::raw::Chain::<u32>::new();
    unsafe {
        hooks.chain_push(&source, last);
        hooks.chain_push(&target, first);
        let detached = hooks.detach::<false>(&source, last);
        hooks.push(detached, &target);
    }
    assert!(source.is_empty());
    assert_eq!(source.len(), 0);
    assert_eq!(target.len(), 2);
    assert_eq!(target.last(), Some(last));
    assert_eq!(hooks[0].hook().next_index(), Some(last));
    assert_eq!(hooks[1].hook().prev_index(), Some(first));
    assert_eq!(hooks[1].hook().next_index(), None);
    for key in keys {
        assert_eq!(target.first(), Some(key));
        unsafe { hooks.detach::<true>(&target, key) }.idle();
    }
    assert_eq!(target.len(), 0);
}
