use crate::data::bytes::scan;

const WIDTH: usize = 64;

#[derive(Clone, Copy)]
enum Text<'a> {
    Bytes(&'a [u8]),
    Whole(&'a str),
}

/// a text, and where it leaves `SET` next, looked up 128 bytes ahead
#[derive(Clone, Copy)]
pub struct Ahead<'a, const SET: u128> {
    text: Text<'a>,
    base: usize,
    low: u64,
    high: u64,
}

impl<'a, const SET: u128> From<&'a str> for Ahead<'a, SET> {
    fn from(text: &'a str) -> Self {
        let bytes = text.as_bytes();
        Self {
            text: Text::Whole(text),
            base: 0,
            low: Self::look::<false>(bytes, 0),
            high: Self::look::<false>(bytes, WIDTH),
        }
    }
}

impl<'a, const SET: u128> Ahead<'a, SET> {
    #[inline(always)]
    pub fn new(text: &'a [u8]) -> Self {
        Self {
            text: Text::Bytes(text),
            base: 0,
            low: Self::look::<true>(text, 0),
            high: Self::look::<true>(text, WIDTH),
        }
    }

    #[inline(always)]
    pub const fn as_bytes(&self) -> &'a [u8] {
        match self.text {
            Text::Bytes(text) => text,
            Text::Whole(text) => text.as_bytes(),
        }
    }

    fn reach(&mut self, at: usize) {
        let gone = at.wrapping_sub(self.base);
        if gone >= WIDTH {
            self.base = at - at % WIDTH;
            let old = (gone < 2 * WIDTH).then_some(self.high);
            (self.low, self.high) = Self::slide(self.as_bytes(), self.is_whole(), self.base, old);
        }
    }

    #[inline(always)]
    pub fn marks(&mut self, at: usize) -> [u64; 2] {
        self.reach(at);
        [self.low & u64::MAX << (at % WIDTH), self.high]
    }

    #[inline(always)]
    pub fn advance(&mut self) -> u64 {
        self.base = self.base.wrapping_add(WIDTH);
        self.low = self.high;
        let next = self.base.wrapping_add(WIDTH);
        self.high = Self::lay(self.as_bytes(), self.is_whole(), next);
        self.high
    }

    #[inline(always)]
    pub fn cut(&mut self, from: usize) -> Option<&'a str> {
        self.reach(from);
        let bits = self.low >> (from % WIDTH);
        let to = if bits != 0 {
            from + bits.trailing_zeros() as usize
        } else if self.high != 0 {
            self.base + WIDTH + self.high.trailing_zeros() as usize
        } else {
            let next = self.base.saturating_add(2 * WIDTH);
            Self::far(self.as_bytes(), self.is_whole(), next)
        };
        match self.text {
            Text::Bytes(text) => {
                use crate::data::bytes::scan::sealed::ascii::Ascii;
                let run = text.get(from..to)?;
                Some(Ascii::<SET>(run).as_str())
            }
            Text::Whole(text) => text.get(from..to),
        }
    }

    pub fn widen(&mut self) -> Result<(), std::str::Utf8Error> {
        if let Text::Bytes(text) = self.text {
            use crate::data::bytes::text::Str;
            self.text = Text::Whole(Str::new(text)?.text());
            (self.low, self.high) = Self::slide(text, true, self.base, None);
        }
        Ok(())
    }

    #[inline(always)]
    const fn is_whole(&self) -> bool {
        matches!(self.text, Text::Whole(_))
    }

    #[inline(never)]
    fn slide(text: &[u8], is_whole: bool, base: usize, low: Option<u64>) -> (u64, u64) {
        let low = low.unwrap_or_else(|| Self::lay(text, is_whole, base));
        (low, Self::lay(text, is_whole, base.saturating_add(WIDTH)))
    }

    #[cold]
    #[inline(never)]
    fn far(text: &[u8], is_whole: bool, mut base: usize) -> usize {
        while base < text.len() {
            let bits = Self::lay(text, is_whole, base);
            if bits != 0 {
                return base + bits.trailing_zeros() as usize;
            }
            base += WIDTH;
        }
        text.len()
    }

    #[inline(never)]
    fn lay(text: &[u8], is_whole: bool, from: usize) -> u64 {
        match text.get(from..).and_then(<[u8]>::first_chunk) {
            Some(block) if !is_whole => scan::Class::<SET, true>::block(block),
            Some(block) => scan::Class::<SET, false>::block(block),
            None if is_whole => Self::tail::<false>(text, from),
            None => Self::tail::<true>(text, from),
        }
    }

    #[inline(always)]
    fn look<const STRICT: bool>(text: &[u8], from: usize) -> u64 {
        match text.get(from..).and_then(<[u8]>::first_chunk) {
            Some(block) => scan::Class::<SET, STRICT>::block(block),
            None => Self::tail::<STRICT>(text, from),
        }
    }

    #[inline(always)]
    fn tail<const STRICT: bool>(text: &[u8], from: usize) -> u64 {
        let rest = text.get(from..).unwrap_or_default();
        if rest.is_empty() {
            return 0;
        }
        match text.last_chunk() {
            Some(block) => scan::Class::<SET, STRICT>::block(block) >> (WIDTH - rest.len()),
            None => {
                use crate::proof::range::Slice;
                scan::Class::<SET, STRICT>::few(Slice::prefix(rest))
            }
        }
    }
}
