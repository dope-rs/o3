use crate::depot::map::keyed::pool::{Listed, Live, Owner, Pool};

/// Mutation surface reachable only from inside the keyed map.
///
/// The trait is `pub` so public token methods can name the bound, but no
/// public path reaches it: external code cannot name, implement or call it.
pub trait Cut: Owner {
    fn pool_mut(&mut self) -> &mut Self::Pool;

    fn cut(&mut self, slot: Listed<Self::Pool>);

    fn take(&mut self, slot: Live<Self::Pool>) -> <Self::Pool as Pool>::Record;

    fn shed(&mut self, slot: Live<Self::Pool>);
}
