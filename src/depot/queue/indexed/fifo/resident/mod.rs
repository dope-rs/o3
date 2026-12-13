mod sealed;

use sealed::pairs::Routes;

pub use sealed::{
    loan::{Loan, Replace, Select},
    pairs::{Layout, Pair, Return},
    slots::{Reservation, Run, Slot, Store, Terminal, Ticket},
};

pub trait Domain {
    type Shape: Routes;
    type Meta: Copy;
    type Space;
    const LAST: u32;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Active,
    Marked,
    Detached,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Closed,
    Full,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Installed;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Open,
    Closed,
}
