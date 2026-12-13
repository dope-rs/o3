mod sealed;

pub use sealed::{
    drafts::{Commit, Draft, Error, Failure, Pair, Position, Reservation, Store, StoreError},
    modes::{Chain, Direct, Mode, Staged, Tip},
    rows::{Entry, Parts},
    session::{Idle, Open, Session},
    stages::{
        Access, Active, Backing, Capacity, CopyError, Index, Pending, Prefix, Range, ReplaceError,
        Window, WriteError, Writer,
    },
    tables::{Plan, PlanError, Table},
};

pub trait Format: Copy {
    type Header;
    type Mode: Mode;
    const CHARGE: u32;
    const BITS: u32;
}
