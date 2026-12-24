/// bytes, and where what is left of them begins
///
/// ```
/// let mut text = o3::data::bytes::Rest::from("one two");
/// text.take(4);
/// assert_eq!(text.as_ref(), b"two");
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct Rest<T> {
    bytes: T,
    from: usize,
}

impl<T> From<T> for Rest<T> {
    fn from(bytes: T) -> Self {
        Self { bytes, from: 0 }
    }
}

impl<T: AsRef<[u8]>> AsRef<[u8]> for Rest<T> {
    fn as_ref(&self) -> &[u8] {
        self.bytes.as_ref().get(self.from..).unwrap_or_default()
    }
}

impl AsMut<[u8]> for Rest<Vec<u8>> {
    fn as_mut(&mut self) -> &mut [u8] {
        self.bytes.get_mut(self.from..).unwrap_or_default()
    }
}

impl<T> Rest<T> {
    /// the next `count` bytes are gone
    pub const fn take(&mut self, count: usize) {
        self.from += count;
    }
}

impl Rest<Vec<u8>> {
    /// how much memory it holds, with what is gone
    pub const fn capacity(&self) -> usize {
        self.bytes.capacity()
    }

    /// puts `bytes` behind what is left, which moves to the front once more than that is gone
    pub fn put(&mut self, bytes: &[u8]) {
        let left = self.as_ref().len();
        if self.from >= left {
            self.bytes.drain(..self.bytes.len() - left);
            self.from = 0;
        }
        self.bytes.extend_from_slice(bytes);
    }
}
