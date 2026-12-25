/// the set bits of a word, the lowest first
///
/// ```
/// use o3::data::set::Bits;
///
/// assert!(Bits(0b1010).eq([1, 3]));
/// assert_eq!(Bits(0b1010).after(2), Some(3));
/// assert_eq!(Bits(0b1010).after(4), Some(1));
/// assert_eq!(Bits(0).after(4), None);
/// ```
#[derive(Debug)]
pub struct Bits(pub u128);

impl Bits {
    /// the first one from `from` on, or the first of all
    pub const fn after(self, from: u32) -> Option<u32> {
        let after = self.0 & u128::MAX.unbounded_shl(from);
        let word = if after == 0 { self.0 } else { after };
        if word == 0 {
            None
        } else {
            Some(word.trailing_zeros())
        }
    }
}

impl Iterator for Bits {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        if self.0 == 0 {
            return None;
        }
        let at = self.0.trailing_zeros();
        self.0 &= self.0 - 1;
        Some(at)
    }
}
