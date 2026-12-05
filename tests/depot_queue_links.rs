use o3::depot::{
    self,
    queue::links,
    raw::{Hooks as _, Node},
};

#[test]
fn ring_singleton_endpoints() {
    for slot in [1, 0] {
        let first = links::Index::try_new(0).expect("first ring index");
        let second = links::Index::try_new(1).expect("second ring index");
        let hooks = [first, second].map(|index| Node::vacant((), index.raw(), u32::MAX));
        let ring = links::raw::Cycle::new();
        // SAFETY: both hooks are detached and belong to this reciprocal ring store.
        unsafe {
            ring.push(hooks.as_slice(), first);
            ring.push(hooks.as_slice(), second);
        }
        let removed = [first, second][1 - slot];
        // SAFETY: the two-node ring is reciprocal and `removed` is its front or back.
        unsafe { ring.unlink::<false, 0>(hooks.as_slice(), removed) };
        let survivor = [first, second][slot];
        assert_eq!(ring.first(), Some(survivor));
        assert_eq!(hooks[slot].hook().prev_index(), None);
        assert_eq!(hooks[slot].hook().next_index(), None);
        assert!(!hooks[slot].hook().is_vacant(survivor.get()));
        assert!(hooks[slot].hook().is_linked(survivor.get()));
        assert!(hooks[slot].hook().try_unpark(survivor).is_none());
        assert!(hooks[1 - slot].hook().is_vacant(removed.get()));
        // SAFETY: the surviving head is still this ring's sole live member.
        unsafe { ring.unlink::<true, 0>(hooks.as_slice(), survivor) };
        assert!(ring.is_empty());
        assert!(hooks[slot].hook().is_vacant(survivor.get()));
    }
}

#[test]
fn retains_nonempty_head() {
    let keys = [0, 1, 2].map(|index| links::Index::try_new(index).expect("list index"));
    let hooks = keys.map(|index| Node::vacant((), index.raw(), u32::MAX));
    let list = links::raw::List::new();
    for index in keys {
        // SAFETY: each detached hook belongs to this exact reciprocal list plane.
        unsafe { hooks.link_raw(&list, index, hooks[index.get()].hook()) };
    }
    assert_eq!(list.front(), Some(keys[2].get()));
    // SAFETY: this original list still owns its initialized head without intervening mutation.
    let head = unsafe { list.front_key() };
    assert_eq!(head, keys[2]);
    let middle = hooks[keys[1].get()].hook();
    let adjacent = (middle.prev_index(), middle.next_index());
    // SAFETY: keys[1] is the middle member of this exact reciprocal list.
    unsafe { hooks.unlink_raw(&list, middle) };
    assert_eq!((middle.prev_index(), middle.next_index()), adjacent);
    assert_eq!(hooks[2].hook().next_index(), Some(keys[0]));
    assert_eq!(hooks[0].hook().prev_index(), Some(head));
    // SAFETY: removing the middle preserved this original head's membership.
    unsafe { hooks.unlink_raw(&list, hooks[head.get()].hook()) };
    assert_eq!(list.front(), Some(keys[0].get()));
    // SAFETY: keys[1] is detached; keys[0] is the resulting reciprocal tail.
    unsafe {
        hooks.link_raw(&list, keys[1], hooks[keys[1].get()].hook());
        hooks.unlink_raw(&list, hooks[keys[0].get()].hook());
    }
    assert_eq!(list.front(), Some(keys[1].get()));
    assert_eq!(hooks[1].hook().next_index(), None);
    // SAFETY: keys[1] is now this list's sole live member.
    unsafe { hooks.unlink_raw(&list, hooks[keys[1].get()].hook()) };
    assert!(list.is_empty());
}

#[test]
fn try_unpark_once() {
    let index = links::Index::try_new(0).expect("parked ring index");
    let hooks = [0, 1].map(|index| Node::vacant((), index, u32::MAX));
    let chain = links::raw::Chain::<()>::new();
    // SAFETY: the hook is detached and belongs to this chain's store.
    unsafe { hooks.chain_push(&chain, index) };
    // SAFETY: the hook is the sole reciprocal member of this chain.
    let vacant = unsafe { hooks.chain_unlink(&chain, index) };
    vacant.park();
    assert!(hooks[0].hook().try_unpark(index).is_some());
    assert!(hooks[0].hook().try_unpark(index).is_none());
}

#[test]
fn ring_progress() {
    let keys = [
        links::Index::try_new(0).expect("first ring index"),
        links::Index::try_new(1).expect("middle ring index"),
        links::Index::try_new(2).expect("last ring index"),
    ];
    let hooks = keys.map(|index| Node::vacant((), index.raw(), u32::MAX));
    let ring = links::raw::Cycle::new();
    // SAFETY: all hooks are detached and belong to this reciprocal ring store.
    unsafe {
        for key in keys {
            ring.push(hooks.as_slice(), key);
        }
    }
    assert_eq!(ring.first(), Some(keys[0]));
    // SAFETY: the three-node ring is reciprocal and `keys[0]` is its front.
    unsafe { ring.unlink::<true, 0>(hooks.as_slice(), keys[0]) };
    assert_eq!(ring.first(), Some(keys[1]));
    assert_eq!(hooks[1].hook().next_index(), Some(keys[2]));
    assert_eq!(hooks[2].hook().prev_index(), Some(keys[1]));
    // SAFETY: the two-node ring is reciprocal and `keys[2]` is its back.
    unsafe { ring.unlink::<false, 0>(hooks.as_slice(), keys[2]) };
    assert_eq!(ring.first(), Some(keys[1]));
    assert_eq!(hooks[1].hook().prev_index(), None);
    assert_eq!(hooks[1].hook().next_index(), None);
    // SAFETY: the ring is a valid singleton with `keys[1]` as its head.
    unsafe { ring.advance(hooks.as_slice(), keys[1]) };
    assert_eq!(ring.first(), Some(keys[1]));
    // SAFETY: the singleton head is the only live member.
    unsafe { ring.unlink::<true, 0>(hooks.as_slice(), keys[1]) };
    assert!(ring.is_empty());
}

#[test]
fn parks_then_becomes_idle() {
    let index = links::Index::try_new(3).expect("index");
    let hook = links::Hook::new(index);
    // SAFETY: this fresh local hook has no topology or other detached capability.
    links::Detached::from_source(unsafe { depot::raw::Proof::new((&hook, index)) }).park();
    let detached = hook.try_unpark(index).expect("parked");
    assert!(hook.try_unpark(index).is_none());
    detached.idle();
    assert!(hook.is_vacant(index.get()));
}
