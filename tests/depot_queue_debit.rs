pub mod common;

use common::depot::queue::Fair;
use o3::{
    base::cell::region,
    depot::queue::pool::fair::credit::{Debit, Payloads},
    mem::credit::fair,
};

#[test]
fn moves_debit() {
    region::Seed::scope(&mut (), |seed, ()| {
        let pool = Payloads::new([0, 3, 4], [0; 3], [0, 3, 4]);
        let Fair(_, _, owner) =
            Fair::<(), (), (), fair::Bytes>::try_new(seed, 2, 2, pool).expect("lanes");
        let [other, charged] = [0, 1].map(|i| owner.try_route(i).expect("lane").key());
        let lane = owner.route(charged);
        let amount = fair::Value::saved([3, 4]);
        let debit = Debit::try_new(&lane, amount).expect("private reserve");
        let adjacent = Debit::try_new(&owner.route(other), amount).expect("independent reserve");
        assert_eq!(debit.amount(), &amount);
        assert_eq!(
            Debit::try_new(&lane, fair::Value::saved([1, 0])).err(),
            Some(fair::Cause::Exhausted {
                axis: fair::Axis::ALL[1],
                required: 1,
                available: 0,
            })
        );
        let moved = owner;
        assert!(debit.release(&moved).is_none());
        let next = Debit::try_new(&moved.route(charged), amount).expect("exact refund");
        assert!(next.release(&moved).is_none());
        assert!(adjacent.release(&moved).is_none());
    });
}
