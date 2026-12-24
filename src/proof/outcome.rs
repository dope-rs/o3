/// below or above a range
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Diverge<L, H> {
    Lesser(L),
    Above(H),
}

/// nothing there
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Dry;

/// all `cap` places are taken
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Crowded<C> {
    pub cap: C,
}

/// more is asked for than there is
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Dearth<N, S> {
    pub need: N,
    pub spare: S,
}

/// two numbers whose sum is too large
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Overload<A, B> {
    pub left: A,
    pub right: B,
}

/// two lengths that had to be the same
#[derive(Debug, Eq, PartialEq)]
pub struct Unequal<T, S> {
    pub target: T,
    pub source: S,
}

/// nothing left to give
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Depleted;

/// what stands in place of what was asked for
#[derive(Debug, Eq, PartialEq)]
pub struct Errant<K>(pub K);

/// it was there before
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Alike;

/// so many are missing at the end
#[derive(Debug, Eq, PartialEq)]
pub struct Clipped<S> {
    pub rest: S,
}
