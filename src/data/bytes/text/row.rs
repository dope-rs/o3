/// a text and what stands beside it, told apart by its first sixteen letters as one number
#[derive(Clone, Copy)]
pub(super) struct Row<'a, V> {
    head: u128,
    pub(super) text: &'a str,
    pub(super) value: V,
}

impl<'a, V: Copy + Ord> Row<'a, V> {
    pub(super) fn new(text: &'a str, value: V) -> Self {
        let head = match text.as_bytes().first_chunk() {
            Some(head) => u128::from_be_bytes(*head),
            None => {
                use crate::proof::range::Slice;
                Slice::prefix(text.as_bytes()).word(0).swap_bytes()
            }
        };
        Self { head, text, value }
    }

    pub(super) fn is_before(&self, other: &Self) -> bool {
        self.head < other.head
            || self.head == other.head && is_less(self.text, self.value, other.text, other.value)
    }
}

/// of two rows with the same head: the letters behind it, then the length, as a head has NULs where a text is over
#[cold]
fn is_less<V: Ord>(one: &str, a: V, two: &str, b: V) -> bool {
    let (tail, other) = (one.as_bytes().get(16..), two.as_bytes().get(16..));
    (tail, one.len(), a) < (other, two.len(), b)
}
