use core::{ops::Range, ptr};

#[derive(Debug)]
pub enum RepairError {
    Bounds {
        capacity: usize,
        source: Range<usize>,
        destination: usize,
    },
}

pub struct Repair<'a> {
    bytes: &'a mut [u8],
    read: usize,
    start: usize,
    written: usize,
}

impl<'a> Repair<'a> {
    pub fn try_new(
        bytes: &'a mut [u8],
        source: Range<usize>,
        dst: usize,
    ) -> Result<Self, RepairError> {
        let capacity = bytes.len();
        if let Some(read) = source.start.checked_sub(dst)
            && source.start <= source.end
            && let Some(bytes) = bytes.get_mut(dst..source.end)
        {
            Ok(Self {
                bytes,
                read,
                start: dst,
                written: 0,
            })
        } else {
            Err(RepairError::Bounds {
                capacity,
                source,
                destination: dst,
            })
        }
    }

    pub fn decode<const ESCAPE: u8>(
        mut self,
        decode: impl Fn(u8, u8) -> Option<u8>,
    ) -> Range<usize> {
        let mut next = None;
        loop {
            let byte = match next {
                Some(byte) => byte,
                None => {
                    self.literal::<ESCAPE>();
                    let Some(byte) = self.token::<ESCAPE>(&decode) else {
                        break;
                    };
                    byte
                }
            };
            next = self.scalar::<ESCAPE>(byte, &decode);
        }
        self.start..self.start + self.written
    }

    fn rest(&self) -> &[u8] {
        unsafe { self.bytes.get_unchecked(self.read..) }
    }

    fn literal<const ESCAPE: u8>(&mut self) {
        let rest = self.rest();
        let len = rest
            .iter()
            .position(|byte| *byte == ESCAPE || !byte.is_ascii())
            .unwrap_or(rest.len());
        if len != 0 && self.read != self.written {
            let ptr = self.bytes.as_mut_ptr();
            unsafe { ptr::copy(ptr.add(self.read), ptr.add(self.written), len) };
        }
        self.read += len;
        self.written += len;
    }

    fn token<const ESCAPE: u8>(&mut self, decode: &impl Fn(u8, u8) -> Option<u8>) -> Option<u8> {
        let (&byte, tail) = self.rest().split_first()?;
        if byte == ESCAPE
            && let [high, low, ..] = tail
            && let Some(decoded) = decode(*high, *low)
        {
            self.read += 3;
            Some(decoded)
        } else {
            self.read += 1;
            Some(byte)
        }
    }

    fn scalar<const ESCAPE: u8>(
        &mut self,
        first: u8,
        decode: &impl Fn(u8, u8) -> Option<u8>,
    ) -> Option<u8> {
        let width = match first {
            0x00..=0x7f => {
                self.write(&[first]);
                return None;
            }
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => {
                self.write(b"?");
                return None;
            }
        };
        let mut bytes = [first, 0, 0, 0];
        for (index, slot) in bytes[1..width].iter_mut().enumerate() {
            match self.token::<ESCAPE>(decode) {
                Some(byte @ 0x80..=0xbf) => *slot = byte,
                next => {
                    self.write(&b"????"[..1 + index]);
                    return next;
                }
            }
        }
        let out = match (first, bytes[1]) {
            (0xe0, 0x80..=0x9f)
            | (0xed, 0xa0..=0xbf)
            | (0xf0, 0x80..=0x8f)
            | (0xf4, 0x90..=0xbf) => b"????",
            _ => &bytes,
        };
        self.write(&out[..width]);
        None
    }

    fn write(&mut self, bytes: &[u8]) {
        unsafe {
            ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                self.bytes.as_mut_ptr().add(self.written),
                bytes.len(),
            );
        }
        self.written += bytes.len();
    }
}
