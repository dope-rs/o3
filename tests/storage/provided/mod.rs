mod mapped;
mod pool;

use std::{cell::Cell, mem, num::NonZero};

use crate::common::{Order, buffer::provided::Inline};
use o3::buffer::{
    resident,
    storage::provided::{
        Arenas as _, Roots,
        raw::{Arena, Paid},
    },
};

#[test]
fn nested_arenas() {
    let order = Cell::new(Some(0));
    let mut domain = resident::Domain::new();
    let [left, right] = [1, 2].map(|id| {
        Arena::<_, _>::try_allocate(NonZero::<u32>::MIN)
            .expect("arena")
            .initialize(id)
    });
    let mut arenas = (left, ((), right));
    let result = arenas.scope(&mut domain, |seed, Roots((left, ((), right))), domain| {
        let budget = domain.try_budget(8, seed).expect("budget");
        for root in [left, right] {
            let item = Inline(*b"held", Order(&order, *root.context()));
            let owner = root
                .vacant()
                .expect("vacant")
                .try_insert(item, 4)
                .expect("item")
                .bill::<Paid<()>>()
                .into_shared()
                .try_account(budget)
                .expect("charged");
            mem::forget(owner);
        }
        Err::<(), _>(budget.resident())
    });
    assert_eq!(result, Err(8));
    assert_eq!(order.get(), Some(21));
    arenas.scope(&mut domain, |seed, Roots((left, ((), right))), domain| {
        domain.try_budget(8, seed).expect("refunded");
        assert!(left.vacant().is_some() && right.vacant().is_some());
    });
}
