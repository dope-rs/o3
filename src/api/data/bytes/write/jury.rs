use std::cell;

/// hears whether a text that was lent unread was none
#[derive(Debug, Default)]
pub struct Jury(cell::Cell<bool>);

impl Jury {
    pub const fn new() -> Self {
        Self(cell::Cell::new(false))
    }

    /// as much of it as is a text
    pub(super) fn judge<'a>(&self, bytes: &'a [u8]) -> &'a [u8] {
        use crate::data::bytes::owned::Str;
        match Str::new(bytes) {
            Ok(_) => bytes,
            Err(error) => {
                self.0.set(true);
                &bytes[..error.valid_up_to()]
            }
        }
    }

    /// whether all that were written are texts, asked when none is lent any more
    pub fn is_sure(&mut self) -> bool {
        !*self.0.get_mut()
    }
}
