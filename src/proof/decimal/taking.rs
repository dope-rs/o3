use crate::proof::{
    self,
    decimal::{self, rules::forms},
    outcome, range,
};
use std::{convert, fmt};

/// how many digits make a number, and what may stand behind them
pub trait Taking: proof::Decree {
    type Shortage: fmt::Debug + forms::Enough;
    type Longer: Copy + fmt::Debug + forms::Cause;
    type Residue<'a>: Copy;
    type Misread: Copy + fmt::Debug + for<'a> forms::Tail<'a, Self::Residue<'a>>;
    type Danger: decimal::Risk;
    const LEAST: usize;
    const MOST: usize;
}

impl Taking for decimal::Entire {
    type Shortage = outcome::Dry;
    type Longer = convert::Infallible;
    type Residue<'a> = ();
    type Misread = u8;
    type Danger = decimal::Growing;
    const LEAST: usize = 1;
    const MOST: usize = usize::MAX;
}
impl Taking for decimal::Prelude {
    type Shortage = outcome::Dry;
    type Longer = convert::Infallible;
    type Residue<'a> = &'a [u8];
    type Misread = convert::Infallible;
    type Danger = decimal::Growing;
    const LEAST: usize = 1;
    const MOST: usize = usize::MAX;
}
impl<const N: usize> Taking for decimal::Precise<N> {
    type Shortage = outcome::Clipped<range::Fitted<usize, range::Degree<N>>>;
    type Longer = ();
    type Residue<'a> = ();
    type Misread = u8;
    type Danger = decimal::Modest;
    const LEAST: usize = N;
    const MOST: usize = N;
}
impl<const N: usize> Taking for decimal::Scales<N> {
    type Shortage = convert::Infallible;
    type Longer = ();
    type Residue<'a> = ();
    type Misread = u8;
    type Danger = decimal::Modest;
    const LEAST: usize = 0;
    const MOST: usize = N;
}
