use crate::{
    data::bytes::write::{
        self,
        sealed::pens::ink::{self, Door as _},
        swap,
    },
    proof::outcome,
};
use std::{convert, fmt, marker, mem, ptr, slice};

/// stands for the end of who lent a window that nobody lent
const NOBODY: *mut u32 = ptr::without_provenance_mut(1);

/// a text in a window, on the heap once the window is full
pub struct Spill<'a> {
    base: ptr::NonNull<u8>,
    at: *mut u8,
    end: *mut u8,
    /// the end of who lent its window, null on the heap
    lent: *mut u32,
    window: marker::PhantomData<&'a mut [u8]>,
}

impl<'a> Spill<'a> {
    #[inline(always)]
    pub const fn new(window: &'a mut [u8]) -> Self {
        let len = window.len();
        let base = ptr::NonNull::from_mut(window).cast::<u8>();
        Self {
            base,
            at: base.as_ptr(),
            end: base.as_ptr().wrapping_add(len),
            lent: NOBODY,
            window: marker::PhantomData,
        }
    }

    /// on `bytes` that lie behind `end`, which `finish` moves over the text if it has stayed there
    ///
    /// ```
    /// use o3::data::bytes::write::Spill;
    ///
    /// let (mut bytes, mut end) = ([0; 8], 0);
    /// for word in ["one", "too long", "six"] {
    ///     let mut text = Spill::over(&mut bytes[end as usize..], &mut end);
    ///     text.run(word);
    ///     assert_eq!(text.finish().is_err(), word.len() > 3);
    /// }
    /// assert_eq!(bytes[..end as usize], *b"onesix");
    /// ```
    #[inline(always)]
    pub const fn over(bytes: &'a mut [u8], end: &'a mut u32) -> Self {
        use std::ptr::from_mut;
        let mut text = Self::new(bytes);
        text.lent = from_mut(end);
        text
    }

    #[inline(always)]
    pub const fn is_heap(&self) -> bool {
        self.lent.is_null()
    }

    pub fn count(&self) -> usize {
        self.at.addr() - self.base.addr().get()
    }

    #[inline(always)]
    pub fn spare(&self) -> usize {
        self.end.addr() - self.at.addr()
    }

    #[inline(always)]
    pub fn live(&mut self) -> &mut [u8] {
        // SAFETY: the bytes up to `at` are written and held exclusively
        unsafe { slice::from_raw_parts_mut(self.base.as_ptr(), self.count()) }
    }

    #[inline(always)]
    pub fn truncate(&mut self, len: usize) {
        self.at = self.base.as_ptr().wrapping_add(self.count().min(len));
    }

    /// room for `count` bytes more, on the heap at once if they do not fit where the text lies
    #[inline(always)]
    pub fn reserve(&mut self, count: usize) {
        if count > self.spare() {
            let text = grow(mem::replace(self, Self::new(&mut [])), count);
            mem::forget(mem::replace(self, text));
        }
    }

    pub fn bits(&mut self, most: usize) -> write::Packer<'_, 'a> {
        write::Packer::new(self, most)
    }

    /// a place for exactly `count` bytes behind the text, for a writer that takes a slice
    ///
    /// ```
    /// let mut text = o3::data::bytes::write::Spill::new(&mut []);
    /// text.run("ab");
    /// text.room(3).copy_from_slice(b"cde");
    /// assert_eq!(text.live(), b"abcde");
    /// ```
    pub fn room(&mut self, count: usize) -> &mut [u8] {
        self.reserve(count);
        if self.is_heap() {
            self.free()[..count].fill(mem::MaybeUninit::new(0));
        }
        let from = self.count();
        self.at = self.at.wrapping_add(count);
        &mut self.live()[from..]
    }

    #[inline(always)]
    pub fn run(&mut self, source: impl write::Phrase) {
        use crate::data::bytes::write::sealed::pens::ink::Ink;
        let Ok(wrote) = Ink::write(&source, self);
        self.at = wrote.end();
    }

    #[inline(always)]
    pub fn fit(
        &mut self,
        source: &impl write::Phrase,
    ) -> Result<(), outcome::Dearth<usize, usize>> {
        use crate::data::bytes::write::sealed::pens::pane::Pane;
        let wrote = Pane::from(self.free()).write(source)?;
        self.at = wrote.end();
        Ok(())
    }

    /// so many bytes in its window, or all of them on the heap
    #[inline(always)]
    pub fn finish(self) -> Result<usize, Vec<u8>> {
        if self.is_heap() {
            return Err(self.into());
        }
        let count = self.count();
        if self.lent != NOBODY {
            // SAFETY: `over` borrows this end for as long as the text lives
            unsafe { *self.lent = (*self.lent).wrapping_add(count as u32) }
        }
        Ok(count)
    }
}

impl ink::Door for Spill<'_> {
    type Error = convert::Infallible;

    #[inline(always)]
    fn spare(&self) -> usize {
        self.end.addr() - self.at.addr()
    }

    fn free(&mut self) -> &mut [mem::MaybeUninit<u8>] {
        // SAFETY: the bytes from `at` to `end` are this text's alone, `self` lends them once
        unsafe { slice::from_raw_parts_mut(self.at.cast(), self.end.addr() - self.at.addr()) }
    }

    #[inline(always)]
    fn more(&mut self, need: usize) -> Result<usize, Self::Error> {
        self.reserve(need);
        Ok(self.spare() - need)
    }

    #[inline(always)]
    fn late<const SET: u128>(
        &mut self,
        wrote: ink::Wrote,
        rest: swap::Spelled<'_, SET>,
        free: usize,
    ) -> Result<usize, Self::Error> {
        self.at = wrote.end();
        let left = self.spare() - free - rest.0.len();
        let text = late(mem::replace(self, Self::new(&mut [])), rest, left);
        mem::forget(mem::replace(self, text));
        Ok(self.spare() - left)
    }
}

/// takes what a `Display` says
///
/// ```
/// use std::fmt::Write as _;
///
/// let mut place = [0; 8];
/// let mut text = o3::data::bytes::write::Spill::new(&mut place);
/// for (word, is_heap) in [("item", false), ("customer", true)] {
///     write!(text, "{word}:{}", 9)?;
///     assert_eq!(text.is_heap(), is_heap);
/// }
/// assert_eq!(text.live(), b"item:9customer:9");
/// # Ok::<(), std::fmt::Error>(())
/// ```
impl fmt::Write for Spill<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.run(text);
        Ok(())
    }
}

#[cold]
#[inline(never)]
fn late<'a, const SET: u128>(
    mut text: Spill<'a>,
    rest: swap::Spelled<'_, SET>,
    left: usize,
) -> Spill<'a> {
    text.reserve(rest.0.len() + left + 7);
    text.run(rest);
    text.reserve(left);
    text
}

#[cold]
#[inline(never)]
fn grow(mut text: Spill<'_>, count: usize) -> Spill<'_> {
    let len = text.count();
    if text.is_heap() {
        let mut bytes = Vec::from(text);
        bytes.reserve(count);
        return bytes.into();
    }
    let mut bytes = Vec::with_capacity(count.saturating_add(len).max(2 * len));
    bytes.extend_from_slice(text.live());
    bytes.into()
}

impl From<Vec<u8>> for Spill<'_> {
    fn from(text: Vec<u8>) -> Self {
        use std::ptr::null_mut;
        let (base, len, size) = text.into_parts();
        Self {
            base,
            at: base.as_ptr().wrapping_add(len),
            end: base.as_ptr().wrapping_add(size),
            lent: null_mut(),
            window: marker::PhantomData,
        }
    }
}

impl From<Spill<'_>> for Vec<u8> {
    fn from(text: Spill<'_>) -> Self {
        use std::mem::ManuallyDrop;
        let mut text = ManuallyDrop::new(text);
        if text.is_heap() {
            // SAFETY: leaves once, `text` is not dropped
            unsafe { text.take() }
        } else {
            text.live().to_vec()
        }
    }
}

impl Drop for Spill<'_> {
    #[inline(always)]
    fn drop(&mut self) {
        if self.is_heap() {
            // SAFETY: ends here
            drop(unsafe { self.take() });
        }
    }
}

impl Spill<'_> {
    /// a heap's bytes, taken once
    #[inline(always)]
    unsafe fn take(&mut self) -> Vec<u8> {
        let size = self.end.addr() - self.base.addr().get();
        // SAFETY: a `Vec` of this length and capacity was taken apart, the caller takes it once
        unsafe { Vec::from_raw_parts(self.base.as_ptr(), self.count(), size) }
    }
}

const _: () = assert!(size_of::<Spill<'_>>() == 32);
