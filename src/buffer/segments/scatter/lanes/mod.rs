use crate::{
    alloc,
    buffer::segments::scatter,
    depot::{self, queue::pool},
};

mod sealed;

pub use sealed::{
    bindings::{Binding, Reserve, Spans, Trim, Vacant},
    members::{Member, Released},
};

type State = Option<scatter::raw::Anchor>;

pub struct Lanes<'d>(pool::Lanes<Member<'d>, State>);

impl<'d> Lanes<'d> {
    pub fn try_new(plan: pool::Plan) -> Result<Self, alloc::Error> {
        pool::Lanes::try_new(plan).map(Self)
    }

    pub fn try_bind_mut(&mut self, index: usize) -> Result<Binding<'_, 'd>, depot::Bounds> {
        self.0.try_bind_mut(index).map(Binding)
    }
}
