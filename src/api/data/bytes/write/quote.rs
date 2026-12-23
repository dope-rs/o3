use crate::{data::bytes::write, store};

/// a string of JSON
#[derive(Clone, Copy, Debug)]
pub struct Quote<'a>(pub &'a str);

impl write::Phrase for Quote<'_> {
    const TEXT: store::Sealed = store::Sealed(true);

    #[inline(always)]
    fn stream<W: write::Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        use crate::data::bytes::write::Text;
        out.append(b"\"")?;
        Text(self.0).stream(out)?;
        out.append(b"\"")
    }
}
