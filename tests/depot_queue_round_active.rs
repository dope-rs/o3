use o3::depot::{
    queue::{
        links,
        round::{Join, phase},
    },
    raw,
};

#[test]
fn preserves_rotation() {
    let keys = [0, 1, 2].map(|index| links::Index::try_new(index).expect("index"));
    let hooks = keys.map(|index| raw::Node::vacant((), index, None));
    let lanes = [keys[0], keys[1]].map(|index| raw::Node::vacant((), index, None));
    let entries = [links::raw::Chain::new(), links::raw::Chain::new()];
    let active = links::raw::Cycle::new();
    for (insert, lane, row) in [
        (true, 0, 0),
        (true, 0, 1),
        (true, 1, 2),
        (false, 0, 0),
        (false, 1, 2),
        (false, 0, 1),
    ] {
        let join = Join {
            hooks: hooks.as_slice(),
            lanes: lanes.as_slice(),
            entries: &entries[lane],
            active: &active,
            index: keys[lane],
        };
        let key = keys[row];
        if insert {
            Join::insert(unsafe { raw::Proof::round(join, key, phase::Vacant) });
            continue;
        }
        assert_eq!(active.first(), Some(join.index));
        assert_eq!(join.entries.first(), Some(key));
        let removed = if lane == 1 {
            Join::remove(unsafe { raw::Proof::round(join, key, phase::Linked) })
        } else {
            Join::head::<true>(unsafe { raw::Proof::round(join, key, phase::Head) })
        };
        removed.idle();
    }
    assert!(active.is_empty());
}
