use o3::{
    base::cell::region,
    buffer::{resident, write::consume},
};

/// Capacity of a scoped resident test domain.
pub struct Capacity(pub usize);

impl Capacity {
    #[track_caller]
    pub fn rejects<T>(self, result: Result<T, consume::Error>, need: usize) {
        let actual = result.err().map(|error| {
            let (need, room) = error.into_parts();
            (need.get(), room)
        });
        assert_eq!(actual, Some((need, self.0)));
    }

    #[track_caller]
    pub fn scope(self, op: impl for<'d> FnOnce(resident::Budget<'d, ()>)) {
        assert_eq!(self.try_scope(op), Ok(()));
    }

    pub fn try_scope<R>(
        self,
        op: impl for<'d> FnOnce(resident::Budget<'d, ()>) -> R,
    ) -> Result<R, resident::Reuse> {
        let mut domain = resident::Domain::new();
        region::Seed::scope(&mut domain, |seed, domain| {
            let budget = domain.try_budget(self.0, seed)?;
            Ok(op(budget))
        })
    }
}
