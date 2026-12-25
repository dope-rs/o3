use crate::proof;

mod sealed;
mod tenure;
pub use sealed::{between::Between, degree::Degree, fitted::Fitted, reach::Reach, slice::Slice};
pub use tenure::Tenure;

/// a `u32` of `LOW..=HIGH`
///
/// ```
/// use o3::proof::range;
///
/// let few: range::U32<1, 100> = range::U32::fixed::<20>();
/// assert_eq!(few, 20);
/// assert!(range::U32::<1, 100>::try_new(0).is_err());
/// ```
pub type U32<const LOW: u64, const HIGH: u64> = Fitted<u32, Between<LOW, HIGH>>;
/// a `u8` of `LOW..=HIGH`
pub type U8<const LOW: u64, const HIGH: u64> = Fitted<u8, Between<LOW, HIGH>>;
/// a `u16` of `LOW..=HIGH`
pub type U16<const LOW: u64, const HIGH: u64> = Fitted<u16, Between<LOW, HIGH>>;
/// a `u64` of `LOW..=HIGH`
pub type U64<const LOW: u64, const HIGH: u64> = Fitted<u64, Between<LOW, HIGH>>;
/// a `usize` of `LOW..=HIGH`
pub type Usize<const LOW: u64, const HIGH: u64> = Fitted<usize, Between<LOW, HIGH>>;
/// a `i8` of `LOW..=HIGH`
pub type I8<const LOW: u64, const HIGH: u64> = Fitted<i8, Between<LOW, HIGH>>;
/// a `i16` of `LOW..=HIGH`
pub type I16<const LOW: u64, const HIGH: u64> = Fitted<i16, Between<LOW, HIGH>>;
/// a `i32` of `LOW..=HIGH`
pub type I32<const LOW: u64, const HIGH: u64> = Fitted<i32, Between<LOW, HIGH>>;
/// a `i64` of `LOW..=HIGH`
pub type I64<const LOW: u64, const HIGH: u64> = Fitted<i64, Between<LOW, HIGH>>;
/// a `isize` of `LOW..=HIGH`
pub type Isize<const LOW: u64, const HIGH: u64> = Fitted<isize, Between<LOW, HIGH>>;

/// a range from `LOW` to `HIGH`, of this crate alone
///
/// ```compile_fail,E0277
/// enum Mine {}
/// impl o3::proof::range::Clause for Mine {
///     const LOW: u64 = 0;
///     const HIGH: u64 = 9;
/// }
/// ```
pub trait Clause: proof::Decree + Sized {
    const LOW: u64;
    const HIGH: u64;
}

const _: () = {
    use std::num::NonZeroU32;

    assert!(size_of::<Option<Fitted<NonZeroU32, Degree<65535>>>>() == 4);
    assert!(size_of::<Slice<'_, 64>>() == size_of::<&[u8]>());
};
