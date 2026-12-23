mod sealed;
mod tenure;
pub(super) use sealed::decree::Decree;
pub use sealed::{between::Between, degree::Degree, fitted::Fitted, reach::Reach, slice::Slice};
pub use tenure::Tenure;

/// a range from `LOW` to `HIGH`, of this crate alone
///
/// ```compile_fail,E0277
/// enum Mine {}
/// impl o3::proof::range::Clause for Mine {
///     const LOW: u64 = 0;
///     const HIGH: u64 = 9;
/// }
/// ```
pub trait Clause: Decree + Sized {
    const LOW: u64;
    const HIGH: u64;
}

const _: () = {
    use std::num::NonZeroU32;

    assert!(size_of::<Option<Fitted<NonZeroU32, Degree<65535>>>>() == 4);
    assert!(size_of::<Slice<'_, 64>>() == size_of::<&[u8]>());
};
