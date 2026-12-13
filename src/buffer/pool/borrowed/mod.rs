pub use error::Error;
pub use sealed::{
    framing::{Frame, Framing},
    sections::{Buf, Open, Section, Sections, Tag},
    slice::{Frozen, Slice},
};
pub use source::Source;

mod error;
mod sealed;
mod source;
