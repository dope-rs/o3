pub(in crate::buffer) use init::{Complete, Init};

mod init;

pub trait Empty: Sized {
    const EMPTY: Self;
}
