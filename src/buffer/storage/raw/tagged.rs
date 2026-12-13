use std::num::NonZero;

pub struct Tagged<'a, const TAG: usize, const LEN: usize, const HEAD: usize>(&'a [u8]);

impl<'a, const TAG: usize, const LEN: usize, const HEAD: usize> Tagged<'a, TAG, LEN, HEAD> {
    /// # Safety
    /// Each complete HEAD-byte header contains a nonzero native u32 at TAG and
    /// a native u32 at LEN counting the payload before the next header or end.
    pub unsafe fn new(bytes: &'a [u8]) -> Self {
        const {
            assert!(TAG + size_of::<u32>() <= HEAD);
            assert!(LEN + size_of::<u32>() <= HEAD);
        }
        Self(bytes)
    }
}

impl<'a, const TAG: usize, const LEN: usize, const HEAD: usize> Iterator
    for Tagged<'a, TAG, LEN, HEAD>
{
    type Item = (NonZero<u32>, &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        if self.0.is_empty() {
            return None;
        }
        let head = self.0.as_ptr();
        unsafe {
            let tag = head.add(TAG).cast::<NonZero<u32>>().read_unaligned();
            let len = head.add(LEN).cast::<u32>().read_unaligned() as usize;
            let (record, rest) = self.0.split_at_unchecked(HEAD + len);
            self.0 = rest;
            Some((tag, record.get_unchecked(HEAD..)))
        }
    }
}
