use crate::store::layout;
use std::cell;

/// words of bits, none is set at first; memory that nobody has touched costs nothing
///
/// ```
/// use o3::data::set::Marks;
///
/// let marks = Marks::<2>::new()?;
/// marks.put(3);
/// marks.put(70);
/// assert_eq!([marks.take(0), marks.take(1), marks.take(1)], [1 << 3, 1 << 6, 0]);
/// # Ok::<(), o3::store::layout::Starved>(())
/// ```
pub struct Marks<const W: usize>(Box<[cell::Cell<u64>; W]>);

impl<const W: usize> Marks<W> {
    pub fn new() -> Result<Self, layout::Starved> {
        use crate::store::vector::Pile;
        Ok(Self(Pile::zeroed()?))
    }

    pub fn put(&self, at: u32) {
        let word = &self.0[(at / 64) as usize];
        word.set(word.get() | 1 << (at % 64));
    }

    /// takes out what is set in this word
    pub fn take(&self, word: u32) -> u64 {
        self.0[word as usize].take()
    }
}
