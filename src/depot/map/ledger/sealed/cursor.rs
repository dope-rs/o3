use std::ptr;

type Span<'a> = (&'a [u8], &'a [u8]);

#[derive(Clone, Copy, Default)]
pub(super) struct Cursor(pub(super) u32);

impl Cursor {
    pub(super) fn advance(self, len: usize, capacity: usize) -> Self {
        let start = self.0 as usize;
        let tail = capacity - start;
        let next = if len >= tail { len - tail } else { start + len };
        Self(next as u32)
    }

    pub(super) fn distance(self, end: Self, capacity: u32) -> u32 {
        if end.0 >= self.0 {
            end.0 - self.0
        } else {
            end.0 + (capacity - self.0)
        }
    }

    pub(super) unsafe fn span(self, arena: &[u8], len: usize) -> Span<'_> {
        if len == 0 {
            return (&[], &[]);
        }
        let start = self.0 as usize;
        let first = len.min(arena.len() - start);
        unsafe {
            (
                arena.get_unchecked(start..start + first),
                arena.get_unchecked(..len - first),
            )
        }
    }

    pub(super) unsafe fn write(self, arena: &mut [u8], bytes: &[u8]) -> Self {
        if bytes.is_empty() {
            return self;
        }
        let start = self.0 as usize;
        let first = bytes.len().min(arena.len() - start);
        let base = arena.as_mut_ptr();
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), base.add(start), first);
            if first < bytes.len() {
                ptr::copy_nonoverlapping(bytes.as_ptr().add(first), base, bytes.len() - first);
            }
        }
        self.advance(bytes.len(), arena.len())
    }

    pub(super) unsafe fn duplicate(self, arena: &mut [u8], offset: Self, mut len: usize) -> Self {
        let capacity = arena.len();
        let base = arena.as_mut_ptr();
        let mut source = offset;
        let mut target = self;
        while len != 0 {
            let from = source.0 as usize;
            let to = target.0 as usize;
            let chunk = len.min(capacity - from).min(capacity - to);
            unsafe { ptr::copy_nonoverlapping(base.add(from), base.add(to), chunk) };
            source = source.advance(chunk, capacity);
            target = target.advance(chunk, capacity);
            len -= chunk;
        }
        target
    }
}
