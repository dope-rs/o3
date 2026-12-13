use crate::buffer::{self, pool::borrowed};

#[repr(transparent)]
pub struct Frozen<'pool> {
    pub(super) lease: borrowed::Slice<'pool>,
}

impl Frozen<'_> {
    pub fn as_slice(&self) -> &[u8] {
        self.lease.as_slice()
    }
}

impl AsRef<[u8]> for Frozen<'_> {
    fn as_ref(&self) -> &[u8] {
        self.lease.as_slice()
    }
}

impl buffer::Residency for Frozen<'_> {
    fn resident(&self) -> usize {
        self.lease.resident()
    }
}

unsafe impl buffer::raw::Source for Frozen<'_> {}

const _: () = assert!(size_of::<Option<Frozen<'static>>>() == size_of::<Frozen<'static>>());
