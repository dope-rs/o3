pub mod common;

use common::{Order, depot::queue::Fair};
use o3::{
    base::cell::region,
    depot::queue::pool::fair::credit::{Payloads, Pending, Receipt, Record},
};
use std::cell::Cell;

#[test]
fn order_cutoff() {
    region::Seed::scope(&mut (), |seed, ()| {
        let order = Cell::new(Some(0));
        let pool = Payloads::new([1; 3], [1; 3], [2; 3]);
        let Fair(mut token, mut issue, owner) =
            Fair::<_, (), u8, [usize; 2]>::try_new(seed, 4, 2, pool).expect("lanes");
        let [lane, other] = [0, 1].map(|i| owner.try_route(i).expect("lane"));
        let first = lane.group::<0>().expect("single");
        let receipt = first.reserve(&mut issue).expect("front").register(
            &mut token,
            Record::new(Order(&order, 1), Some(Order(&order, 2)), 11),
        );
        let slot = receipt.ordinal();
        let old = lane.cutoff(&token);
        let mut pending = Pending::from(receipt);
        assert!(Receipt::finish(pending.occupied().expect("linked"), &mut token).is_err());
        let mut group = Pending::new();
        lane.group::<1>()
            .expect("pair")
            .reserve(&mut issue)
            .expect("suffix")
            .publish_into(
                &mut token,
                &mut group,
                ([Order(&order, 3)].into(), 33),
                Record::new(Order(&order, 4), None, 44),
            );
        let tail = lane.cutoff(&token);
        assert!(old.live(&owner, &token) == old);
        assert!(other.live_cutoff(old, &token).is_empty());
        assert_eq!(lane.front_tag(&token).expect("oldest").1, 1);
        let front = lane.front(&mut token).expect("front");
        assert!(front.cutoff() == old);
        let (bound, signal, _, _) = front.split();
        let (left, tag, parked) = bound.pop();
        assert_eq!(left.get(), 2);
        assert!(parked.is_none());
        drop(tag);
        drop(signal.take());
        assert_eq!(order.get(), Some(12));
        let mut batch =
            Receipt::finish(pending.occupied().expect("batch"), &mut token).expect("unlinked");
        let (_, data, queue) = batch.observe();
        assert!(old.live(&owner, &token).is_empty());
        assert!(lane.live_cutoff(tail, &token) == tail);
        assert_eq!((*data, queue.queued()), (11, [0; 3]));
        let _held = other
            .group::<0>()
            .expect("single")
            .reserve(&mut issue)
            .expect("sibling")
            .register(&mut token, Record::new(Order(&order, 5), None, 55));
        assert!(batch.into_inner().retire(&mut token).complete().is_some());
        let reused = first
            .reserve(&mut issue)
            .expect("only free slot")
            .register(&mut token, Record::new(Order(&order, 6), None, 66));
        assert_eq!(reused.ordinal(), slot);
        assert!(old.live(&owner, &token).is_empty());
        let (_, members) = group.split().expect("pair");
        let command = members.into_iter().next().expect("member");
        assert!(command.retire(&mut token).complete().is_none());
        let mut front = lane.front(&mut token).expect("parked member");
        assert_eq!(front.terminal_tag().expect("same group").1, 4);
        assert!(front.parts().is_none());
        let (_, tag, parked) = front.split().0.pop();
        drop(tag);
        parked.expect("single retirement").defer();
        assert!(
            owner
                .retiring(&mut token)
                .expect("queued")
                .complete()
                .is_some()
        );
        assert!(lane.front(&mut token).expect("terminal").cutoff() == tail);
    });
}
