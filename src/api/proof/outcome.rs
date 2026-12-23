#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Diverge<L, H> {
    Lesser(L),
    Above(H),
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Dry;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Crowded<C> {
    pub cap: C,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Dearth<N, S> {
    pub need: N,
    pub spare: S,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Overload<A, B> {
    pub left: A,
    pub right: B,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Unequal<T, S> {
    pub target: T,
    pub source: S,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Depleted;

#[derive(Debug, Eq, PartialEq)]
pub struct Errant<K>(pub K);

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Alike;

#[derive(Debug, Eq, PartialEq)]
pub struct Clipped<S> {
    pub rest: S,
}
