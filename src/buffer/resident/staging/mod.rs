//! Bounded incremental receive storage with a precharged warm path.

use std::num;

pub(in crate::buffer) use header::Header;
pub use layout::Layout;
pub use plan::Plan;
pub(in crate::buffer) use sealed::buf::{Reserve, State};
pub use sealed::{buf::Buf, pool::Pool};

use crate::buffer::pool::LayoutError;

mod header;
mod layout;
mod plan;
pub mod reserve;
mod sealed;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    ZeroWarm,
    WarmTooHigh {
        warm: num::NonZero<usize>,
        limit: usize,
    },
    LimitTooWide {
        limit: num::NonZero<usize>,
    },
    ZeroBuffers,
    SlotsAdd {
        buffers: num::NonZero<usize>,
        shared: usize,
    },
    SlotsTooWide {
        buffers: num::NonZero<usize>,
        shared: usize,
        cause: num::TryFromIntError,
    },
    Pool(LayoutError),
    ResidentSize {
        buffers: num::NonZero<usize>,

        plan: Plan,
        shared: usize,
        reserve: usize,
    },
}

#[derive(Clone, Copy)]
enum Mode {
    Local,
    Accounted,
}
