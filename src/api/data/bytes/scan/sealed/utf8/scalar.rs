pub(super) fn is_utf8(text: &[u8]) -> bool {
    str::from_utf8(text).is_ok()
}
