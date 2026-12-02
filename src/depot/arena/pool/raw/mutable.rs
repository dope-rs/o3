/// Pinned mutation preserves the retirement policy's initialized invariant.
/// # Safety
/// Every mutation admitted through this policy must leave the initialized value valid for its retirement operation without moving any pinned fields.
pub unsafe trait Mutable<T, C>: super::Policy<T, C> {}

unsafe impl<T, C> Mutable<T, C> for () {}
