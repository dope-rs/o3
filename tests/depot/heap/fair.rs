use o3::{
    base::cell::region,
    depot::{capacity, heap::keyed, map::Entry},
};

#[test]
fn schedules_residents() {
    region::Seed::scope(&mut (), |seed, _| {
        let (mut set, mut queue) =
            keyed::Fair::try_new(capacity::Count::new(2), seed).expect("table");
        for (slot, value) in set.entries().zip([10, 20]) {
            let Entry::Vacant(slot) = slot else {
                unreachable!("empty")
            };
            slot.insert(value).insert();
        }
        let (first, turn) = set.turn().expect("first");
        assert_eq!(*turn.advance(), 10);
        let (second, turn) = set.turn().expect("second");
        turn.remove();
        {
            let mut entries = set.entries();
            let [Some(Entry::Occupied(a)), Some(Entry::Occupied(b))] =
                [entries.next(), entries.next()]
            else {
                unreachable!("residents")
            };
            let (keyed::State::Ready(a), keyed::State::Idle(b)) = (a.state(), b.state()) else {
                unreachable!("states")
            };
            a.remove().defer(&mut queue, 5);
            b.defer(&mut queue, 8);
        }
        assert!(set.turn().is_none());
        assert!(queue.pop_due(&mut set, 4).is_none());
        let slot = set.entry(first).expect("live");
        assert_eq!(slot.try_reuse().expect("reuse").replace(30, &mut queue), 10);
        assert!(!set.contains(first));
        assert!(set.entry(first).is_none());
        assert_eq!(queue.first(), Some(&8));
        let due = queue.pop_due(&mut set, 8).expect("due");
        assert_eq!(*due.insert().get(), 20);
        assert_eq!(*set.turn().expect("replacement").1.advance(), 30);
        let keyed::State::Ready(slot) = set.entry(second).expect("ready").state() else {
            unreachable!("ready")
        };
        slot.remove().defer(&mut queue, 9);
        let keyed::State::Waiting(slot) = set.entry(second).expect("waiting").state() else {
            unreachable!("waiting")
        };
        slot.release(&mut queue).discard();
        assert!(queue.first().is_none());
        assert!(!set.contains(second));
    });
}
