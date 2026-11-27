use std::cell::UnsafeCell;

pub struct RawSlot<M, D> {
    pub(in crate::depot) metadata: M,
    pub(in crate::depot) data: UnsafeCell<D>,
}
