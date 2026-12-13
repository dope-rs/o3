use o3::depot::{
    queue::{
        links::Index,
        resident::fifo::{Grants, Permit},
    },
    raw::Proof,
};

#[test]
fn parks_owned_grants() {
    let lanes = [0, 1, 2, 3].map(|i| Index::try_new(i).expect("lane"));
    let mut queue = Grants::<_, u32, Box<u32>>::try_new(lanes.len()).expect("four lanes");
    let [first, second, third, last] = [(1, 9), (2, 9), (3, 9), (4, 9)];
    let revised = (1, 10);
    for (lane, key) in lanes.into_iter().zip([first, second, third, last]) {
        Permit::from(unsafe { Proof::physical(&mut queue, lane) })
            .claim(key)
            .continue_value()
            .expect("vacant")
            .arm(key);
    }
    for key in [first, revised] {
        let claim = Permit::from(unsafe { Proof::physical(&mut queue, lanes[0]) }).claim(key);
        assert_eq!(claim.break_value(), Some(None));
        if key == first {
            assert_eq!(queue.front().expect("unchanged").key(), first);
        }
    }
    let stale = queue.front().expect("rotated");
    assert_eq!(stale.key(), second);
    stale.discard();
    let grant = queue.front().expect("next");
    assert_eq!(grant.key(), third);
    grant.park(Box::new(23));
    let stale = Permit::from(unsafe { Proof::physical(&mut queue, lanes[2]) });
    assert!(stale.cancel(last).is_none());
    let lease = Permit::from(unsafe { Proof::physical(&mut queue, lanes[2]) })
        .cancel(third)
        .expect("sole lease");
    assert_eq!(*lease, 23);
    let idle = Permit::from(unsafe { Proof::physical(&mut queue, lanes[2]) });
    assert!(idle.cancel(third).is_none());
    queue.front().expect("last").park(lease);
    let claim = Permit::from(unsafe { Proof::physical(&mut queue, lanes[3]) }).claim(last);
    assert_eq!(claim.break_value().flatten().as_deref(), Some(&23));
    let tail = queue.front().expect("revised");
    assert_eq!(tail.key(), revised);
    tail.park(Box::new(24));
    assert!(queue.front().is_none());
}
