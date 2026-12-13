use std::num::NonZero;

use o3::{
    alloc,
    base::{Either, cell::region},
    buffer::{bytes::window::reserve, resident, storage::text::nested, write::consume},
};

/// Capacity of a scoped resident test domain.
pub struct Capacity(pub usize);

impl Capacity {
    pub fn try_ring<const N: usize>(
        size: NonZero<usize>,
    ) -> Result<reserve::Ring<N>, Either<reserve::Error, alloc::Exhausted>> {
        let plan = reserve::Plan::new(size).map_err(Either::Left)?;
        reserve::Ring::try_new(plan).map_err(Either::Right)
    }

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

#[derive(Clone, Copy)]
pub struct Domain;

impl nested::Grammar for Domain {
    const SHAPES: &'static [nested::Shape; 256] = &{
        let mut tags = [nested::Shape::Invalid; 256];
        tags[0] = nested::Shape::Empty;
        tags[1] = nested::Shape::One;
        tags[2] = nested::Shape::Two;
        tags[4] = nested::Shape::Four;
        tags[5] = nested::Shape::Split;
        tags[8] = nested::Shape::Eight;
        tags[9] = nested::Shape::Bytes;
        tags[10] = nested::Shape::Array;
        tags[11] = nested::Shape::Table;
        tags
    };
}
