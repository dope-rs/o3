use crate::proof::outcome;

/// one decimal digit
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Glyph(u8);

impl Glyph {
    pub const fn parse(byte: u8) -> Result<Self, outcome::Errant<u8>> {
        if byte.is_ascii_digit() {
            Ok(Self(byte))
        } else {
            Err(outcome::Errant(byte))
        }
    }
}

impl From<Glyph> for u8 {
    fn from(glyph: Glyph) -> Self {
        glyph.0 - b'0'
    }
}
