use o3::depot::queue::resident::fifo::Grants;

#[test]
fn parks_owned_grants() {
    let mut queue = Grants::<_, u32, Box<u32>>::try_new(4).expect("four lanes");
    let [first, second, third, last] = [(1, 9), (2, 9), (3, 9), (4, 9)];
    let revised = (1, 10);
    assert!(queue.permit(4).is_none());
    for (lane, key) in [(0, first), (1, second), (2, third), (3, last)] {
        queue
            .permit(lane)
            .expect("lane")
            .claim(key)
            .continue_value()
            .expect("vacant")
            .arm(key);
    }
    for key in [first, revised] {
        let claim = queue.permit(0).expect("head").claim(key);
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
    assert!(queue.permit(2).expect("stale").cancel(last).is_none());
    let lease = queue
        .permit(2)
        .expect("parked")
        .cancel(third)
        .expect("sole lease");
    assert_eq!(*lease, 23);
    assert!(queue.permit(2).expect("idle").cancel(third).is_none());
    queue.front().expect("last").park(lease);
    let claim = queue.permit(3).expect("recipient").claim(last);
    assert_eq!(claim.break_value().flatten().as_deref(), Some(&23));
    let tail = queue.front().expect("revised");
    assert_eq!(tail.key(), revised);
    tail.park(Box::new(24));
    assert!(queue.front().is_none());
}
