use crate::buffer::{self, write};

pub(super) mod field;
pub(super) mod slot;

fn append(out: &mut write::raw::Spare<'_>, bytes: &[u8]) {
    let (len, tail) = buffer::raw::Exclusive::spare_parts(out);
    unsafe { buffer::raw::Transfer::copy_to(bytes, tail.as_mut_ptr().cast()) };
    *len += bytes.len() as u32;
}
