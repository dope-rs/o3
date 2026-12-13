use std::{num::NonZero, ptr};

use o3::{
    base::cell::region,
    depot::{self, queue::links},
};

#[test]
fn keeps_ready_order() {
    region::Seed::scope(&mut (), |seed, ()| {
        let (seed, fixed) = seed.split();
        let (seed, dynamic) = seed.split();
        let (seed, origins) = seed.split();
        let (seed, overflow) = seed.split();
        let mut token = seed.token();
        let (scope, plan) = links::raw::Scope::new(NonZero::<u32>::MIN, fixed);
        let single = links::raw::Rows::<_, u32>::try_new(plan, 0u32).expect("fixed");
        let key = scope.get(0).expect("zero");
        single.push_if_idle(().into(), key);
        single.remove(key);
        assert!(single.is_empty(().into()));

        let (domain, origins) = depot::raw::Domain::new(NonZero::new(2).expect("origins"), origins);
        let (_, invalid) = links::raw::Scope::new(NonZero::<u32>::MAX, overflow);
        assert!(invalid.try_heads(domain.heads()).is_err());
        let (scope, plan) = links::raw::Scope::new(NonZero::new(4).expect("rows"), dynamic);
        let plan = plan.try_heads(domain.heads()).expect("disjoint");
        let rows = links::raw::Rows::<_, Box<u8>, _>::try_new(plan, 0u8).expect("rows");
        let origins = depot::raw::Table::try_new(origins).expect("registry");
        let left = origins.vacant(&mut token).expect("left").insert(()).index;
        let right = origins.vacant(&mut token).expect("right").insert(()).index;
        let (first, held) = rows.select(0).expect("first");
        let middle = scope.get(1).expect("second");
        let last = scope.get(2).expect("third");
        let other = scope.get(3).expect("last");
        assert!(rows.select(scope.capacity().get() as usize).is_none());
        for key in [first, middle, last, first] {
            rows.push_if_idle(left.into(), key);
        }
        rows.push_if_idle(right.into(), other);
        rows.remove(middle);
        rows.remove(middle);
        rows.push_if_idle(right.into(), middle);
        assert!(rows.pop_before(left.into(), Some(first)).is_none());
        let (popped, value) = rows.pop_before(left.into(), None).expect("front");
        assert!(ptr::eq(held, value));
        rows.push_if_idle(left.into(), popped);
        let (next, _) = rows.pop_before(left.into(), Some(first)).expect("next");
        assert_eq!(next.index(), last.index());
        assert!(rows.pop_before(left.into(), Some(first)).is_none());
        rows.remove(middle);
        let (popped, _) = rows.pop_before(right.into(), None).expect("right");
        assert_eq!(popped.index(), other.index());
        assert!(rows.is_empty(right.into()));
        assert!(ptr::eq(rows.get(first), held));
    });
}
