use std::marker;

/// One invariant brand for a fixed index domain.
/// As a proof predicate, the retained key lies within this exact domain's fixed count; no occupancy is claimed.
#[derive(Clone, Copy)]
pub struct Domain<'a> {
    brand: marker::PhantomData<fn(&'a ()) -> &'a ()>,
}
