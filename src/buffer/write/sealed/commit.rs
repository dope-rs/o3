use crate::buffer::{
    bytes::bounded,
    write::{self, Commit},
};

impl Commit for u32 {
    fn commit(out: write::raw::Spare<'_, 0, Self>) {
        *out.target += out.len;
    }
}

impl Commit for bounded::Value<Vec<u8>> {
    fn commit(out: write::raw::Spare<'_, 0, Self>) {
        super::Filled(&mut out.target.0, out.len as usize).publish();
    }
}
