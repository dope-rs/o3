use crate::proof::{self, decimal, decimal::rules::forms};
use std::{convert, fmt};

/// which signs may stand before a number
pub trait Sigils: proof::Decree {
    type Signum: Copy + proof::Primal + forms::Negative<Self::Negated>;
    type Negated: Copy + fmt::Debug + forms::Cause;
    type Positum: Copy + fmt::Debug + forms::Cause;
}

impl Sigils for decimal::Signless {
    type Signum = ();
    type Negated = convert::Infallible;
    type Positum = convert::Infallible;
}

impl Sigils for decimal::Added {
    type Signum = ();
    type Negated = convert::Infallible;
    type Positum = ();
}

impl Sigils for decimal::Minus {
    type Signum = decimal::Polarity;
    type Negated = ();
    type Positum = convert::Infallible;
}

impl Sigils for decimal::Signs {
    type Signum = decimal::Polarity;
    type Negated = ();
    type Positum = ();
}
