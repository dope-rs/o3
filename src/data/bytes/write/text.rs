use crate::{
    data::bytes::{json, write},
    store,
};

/// a text as a string of JSON holds it, without its quotes
#[derive(Clone, Copy, Debug)]
pub struct Text<T>(pub T);

impl write::Phrase for Text<&str> {
    const TEXT: store::Sealed = store::Sealed(true);

    #[inline(always)]
    fn stream<W: write::Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        use crate::data::bytes::write::swap::Spelled;
        out.swap(Spelled(self.0.as_bytes(), json::Escape::WORDS))
    }
}

impl write::Phrase for Text<write::Unread<'_>> {
    const TEXT: store::Sealed = store::Sealed(true);

    #[inline(always)]
    fn stream<W: write::Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        out.unread(self.0, json::Escape::WORDS)
    }
}
