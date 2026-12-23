use crate::proof::outcome;

/// the first byte of a text that is one of those looked for
#[derive(Clone, Copy, Debug)]
pub struct Hit<'a> {
    input: &'a [u8],
    start: usize,
}

impl<'a> Hit<'a> {
    pub const fn find<const N: usize>(
        input: &'a [u8],
        choices: &[u8; N],
    ) -> Result<Self, outcome::Dry> {
        const { assert!(N > 0) }
        let mut tail = input;
        while let Some((word, rest)) = tail.split_first_chunk() {
            let marks = marks(u64::from_le_bytes(*word), choices);
            if marks != 0 {
                let start = input.len() - tail.len() + marks.trailing_zeros() as usize / 8;
                return Ok(Self { input, start });
            }
            tail = rest;
        }
        while let [byte, rest @ ..] = tail {
            let mut set = choices.as_slice();
            while let [choice, others @ ..] = set {
                if *byte == *choice {
                    return Ok(Self {
                        input,
                        start: input.len() - tail.len(),
                    });
                }
                set = others;
            }
            tail = rest;
        }
        Err(outcome::Dry)
    }

    const fn cut<const BEHIND: bool>(self) -> (&'a [u8], &'a [u8]) {
        // SAFETY: `find` saw the byte at `start` inside this input
        unsafe { self.input.split_at_unchecked(self.start + BEHIND as usize) }
    }

    pub const fn sides(self) -> (&'a [u8], &'a [u8]) {
        self.cut::<false>()
    }

    pub const fn split(self) -> (&'a [u8], &'a [u8]) {
        self.cut::<true>()
    }

    pub const fn parts(self) -> (&'a [u8], u8, &'a [u8]) {
        let (head, tail) = self.sides();
        // SAFETY: the tail begins with the byte that was found
        unsafe { (head, *tail.as_ptr(), tail.split_at_unchecked(1).1) }
    }
}

/// a mark in each of the eight bytes that is a choice: the lowest one is right, one above it may lie
const fn marks<const N: usize>(word: u64, choices: &[u8; N]) -> u64 {
    const LOW: u64 = u64::MAX / 255;
    let (mut marks, mut set) = (0, choices.as_slice());
    while let [choice, others @ ..] = set {
        let word = word ^ (LOW * *choice as u64);
        marks |= word.wrapping_sub(LOW) & !word;
        set = others;
    }
    marks & LOW << 7
}

const _: () = assert!(size_of::<Hit<'_>>() == 3 * size_of::<usize>());
