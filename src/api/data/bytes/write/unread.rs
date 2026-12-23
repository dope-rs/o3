use crate::{
    data::bytes::{text, write},
    store,
};

/// a text that is judged while it is written, up to the place where it is none, which the jury is told
///
/// ```
/// use o3::data::bytes::{text::Front, write::{Jury, Scribe as _, Text, Unread}};
///
/// let mut jury = Jury::new();
/// let mut said = String::new();
/// for bytes in [&b"na\xc3\xafve \"x\" and more"[..], b"\"\xff\" and more"] {
///     let (text, _) = Front::split(bytes, 10).expect("ten bytes");
///     let Ok(()) = said.put((Text(Unread::new(text, &jury)), "|"));
/// }
/// assert_eq!(said, r#"naïve \"x\"|\"|"#);
/// assert!(!jury.is_sure());
/// ```
#[derive(Clone, Copy)]
pub struct Unread<'a> {
    pub(super) text: text::Front<'a>,
    pub(super) jury: &'a write::Jury,
}

impl<'a> Unread<'a> {
    pub const fn new(text: text::Front<'a>, jury: &'a write::Jury) -> Self {
        Self { text, jury }
    }
}

impl write::Phrase for Unread<'_> {
    const TEXT: store::Sealed = store::Sealed(true);

    #[inline(always)]
    fn stream<W: write::Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        use crate::data::bytes::write::swap::Table;
        out.unread(*self, Table::NONE)
    }
}
