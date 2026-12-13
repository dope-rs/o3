use o3::{
    alloc,
    base::{
        Either,
        cell::{brand, region},
    },
    depot::queue::{
        links,
        pool::{
            self,
            fair::{self, credit},
        },
    },
    mem,
};
use std::cell::Cell;

pub mod group;
pub mod indexed;
pub mod keyed;
pub mod ring;

type Gate<'d, const ID: u8> = region::Token<region::Identity<'d, ID>>;
pub struct Fair<'d, T, H, V, A>(
    pub Gate<'d, 0>,
    pub Gate<'d, 1>,
    pub credit::Installed<'d, ((), ()), T, H, credit::Items<V, A, false>>,
);

impl<'d, T, H: Default, V, A: credit::Packed> Fair<'d, T, H, V, A> {
    pub fn try_new(
        seed: region::Seed<'d>,
        slots: usize,
        lanes: usize,
        payloads: credit::Payloads,
    ) -> Result<Self, Either<alloc::Error, fair::Error>> {
        let (seed, path) = seed.split();
        let (_, (gate, issue)) = brand::Identity::claim(seed);
        let plan = pool::Plan::fair(slots, lanes).map_err(Either::Right)?;
        let (scope, _) = links::raw::Scope::new(plan.lane_count(), path);
        let owner = credit::Backing::try_items(plan, payloads)?.bind(&issue, scope)?;
        Ok(Self(gate, issue, owner))
    }
}

#[derive(Default)]
pub struct Wake(pub Cell<usize>);

impl mem::Return for &Wake {
    type Item = ();

    fn return_item(self, (): ()) {
        self.0.set(self.0.get() + 1);
    }
}
