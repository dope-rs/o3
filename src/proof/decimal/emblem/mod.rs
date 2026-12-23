use crate::proof::decimal;

pub(super) mod forms;
pub(super) mod integers;

pub trait Emblem {}
impl Emblem for decimal::Signless {}
impl Emblem for decimal::Added {}
impl Emblem for decimal::Minus {}
impl Emblem for decimal::Signs {}
impl Emblem for decimal::Liberal {}
impl Emblem for decimal::Canon {}
impl Emblem for decimal::Minimal {}
impl Emblem for decimal::Modest {}
impl Emblem for decimal::Growing {}
impl Emblem for decimal::Entire {}
impl Emblem for decimal::Prelude {}
impl<const N: usize, R: decimal::Risk> Emblem for decimal::Precise<N, R> {}
impl<const N: usize> Emblem for decimal::Scales<N> {}
