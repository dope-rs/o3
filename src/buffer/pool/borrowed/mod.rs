pub use error::Error;
pub use frame::Frame;
pub use sealed::{
    framing::Framing,
    frozen::Frozen,
    sections::{Buf, Open, Section, Sections, Tag},
    slice::Slice,
};
pub use source::Source;

mod error;
mod frame;
mod sealed;
mod source;
