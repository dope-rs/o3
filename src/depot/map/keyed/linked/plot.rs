use crate::{
    alloc,
    depot::{
        capacity,
        map::{
            Plan,
            keyed::{Cells, Fixed, Store, linked::Link},
        },
    },
};

pub trait Plot: Store<Option<Link>> + Sized {
    type Plan: Copy;
    fn plan(plan: Self::Plan) -> Plan;
    fn try_cells(plan: Self::Plan) -> Result<Cells<Self>, alloc::Error>;
}

impl Plot for Box<[Option<Link>]> {
    type Plan = Plan;

    fn plan(plan: Plan) -> Plan {
        plan
    }

    fn try_cells(plan: Plan) -> Result<Cells<Self>, alloc::Error> {
        Cells::try_new(plan)
    }
}

impl<const N: usize> Plot for Fixed<Option<Link>, N> {
    type Plan = ();

    fn plan((): ()) -> Plan {
        const { assert!(N / 2 <= Plan::MAX.get()) };
        Plan {
            capacity: capacity::Count::new((N / 2) as u32),
        }
    }

    fn try_cells((): ()) -> Result<Cells<Self>, alloc::Error> {
        Cells::try_fixed()
    }
}
