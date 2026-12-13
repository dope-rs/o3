use crate::buffer::Residency;

pub struct Tagged<B, K> {
    tag: K,
    bytes: B,
}

impl<B, K> Tagged<B, K> {
    pub const fn new(bytes: B, tag: K) -> Self {
        Self { tag, bytes }
    }

    pub const fn tag(&self) -> &K {
        &self.tag
    }

    pub fn into_parts(self) -> (B, K) {
        (self.bytes, self.tag)
    }
}

impl<B: AsRef<[u8]>, K> AsRef<[u8]> for Tagged<B, K> {
    fn as_ref(&self) -> &[u8] {
        self.bytes.as_ref()
    }
}

impl<B: Residency, K> Residency for Tagged<B, K> {
    fn resident(&self) -> usize {
        self.bytes.resident()
    }
}
