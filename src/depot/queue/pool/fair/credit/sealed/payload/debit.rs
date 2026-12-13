use crate::{
    depot::queue::{
        links,
        pool::fair::credit::{Installed, Route},
    },
    mem::{self, credit::fair},
};

#[must_use]
pub struct Debit<'d, P, A = [usize; 2]> {
    key: links::raw::Key<'d, P>,
    amount: fair::Value<A, false>,
}

impl<'d, P, A: mem::raw::Amount<2, usize>> Debit<'d, P, A> {
    pub fn try_new<T, H, I>(
        route: &Route<'_, 'd, P, T, H, I>,
        amount: fair::Value<A, false>,
    ) -> Result<Self, fair::Cause<usize, 3>> {
        let (pool, lane, _) = route.balance();
        pool.debit(lane, amount)?;
        Ok(Self {
            key: route.key(),
            amount,
        })
    }

    pub fn amount(&self) -> &fair::Value<A, false> {
        &self.amount
    }

    pub fn release<'s, T, H, I>(self, owner: &'s Installed<'d, P, T, H, I>) -> Option<&'s H> {
        let (pool, lane, target) = owner.route(self.key).balance();
        pool.refund(lane, self.amount);
        pool.has_pending().then_some(target)
    }
}

const _: () = assert!(size_of::<Option<Debit<'static, ()>>>() == 3 * size_of::<usize>());
