pub(super) mod ascii;
pub(super) mod fields;
pub(super) mod join;
pub(super) mod nul;
pub(super) mod parts;
pub(super) mod prefix;
pub(super) mod split;

pub(super) unsafe fn split_at(text: &str, at: usize) -> (&str, &str) {
    unsafe { (text.get_unchecked(..at), text.get_unchecked(at..)) }
}
