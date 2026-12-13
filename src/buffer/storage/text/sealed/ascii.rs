use crate::buffer::{
    storage::{Str, inline::Bytes},
    write::consume::Error,
};

#[derive(Debug)]
#[repr(transparent)]
pub struct Ascii<const CAP: usize>(Bytes<CAP>);

#[repr(transparent)]
pub struct Byte<'a>(&'a mut u8);

impl<const CAP: usize> Ascii<CAP> {
    pub fn try_new(len: usize) -> Result<Self, Error> {
        let mut bytes = Bytes::new();
        bytes.try_reserve(len)?.commit();
        Ok(Self(bytes))
    }

    pub fn slots(&mut self) -> impl Iterator<Item = Byte<'_>> {
        self.0.as_mut().iter_mut().map(Byte)
    }

    pub fn finish(self) -> Str<Bytes<CAP>> {
        unsafe { Str::new(self.0) }
    }
}

impl Byte<'_> {
    pub fn try_lower<const SET: u128>(self, byte: u8) -> Result<(), u8> {
        if !Str::is_allowed::<SET>(byte) {
            return Err(byte);
        }
        *self.0 = byte.to_ascii_lowercase();
        Ok(())
    }
}
