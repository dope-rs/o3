/// decimal digits, eight at a time
pub enum Figures {}

impl Figures {
    pub(crate) const MOST: usize = u64::MAX.ilog10() as usize;
    pub(crate) const TENS: [u64; Self::MOST + 1] = {
        let mut tens = [1; Self::MOST + 1];
        let mut at = 1;
        while at < tens.len() {
            tens[at] = tens[at - 1] * 10;
            at += 1;
        }
        tens
    };

    /// `mass` with the leading digits put behind it, true up to nineteen in all, and what follows them
    ///
    /// ```
    /// use o3::proof::decimal::Figures;
    ///
    /// assert_eq!(Figures::read(0, b"12.5"), (12, &b".5"[..]));
    /// assert_eq!(Figures::read(12, b"5"), (125, &b""[..]));
    /// ```
    #[inline(always)]
    pub fn read(mass: u64, input: &[u8]) -> (u64, &[u8]) {
        let (mut mass, mut rest, mut is_whole) = step(mass, input);
        while is_whole {
            (mass, rest, is_whole) = step(mass, rest);
        }
        (mass, rest)
    }

    #[inline(always)]
    pub const fn word(letters: [u8; 8]) -> (u64, usize) {
        let word = u64::from_le_bytes(letters) ^ 0x3030_3030_3030_3030;
        let other = (word | word.wrapping_add(0x0606_0606_0606_0606)) & 0xf0f0_f0f0_f0f0_f0f0;
        let bits = other.trailing_zeros() & 0x78;
        (eight(word.unbounded_shl(64 - bits)), bits as usize / 8)
    }

    #[inline(always)]
    pub(crate) fn group(few: u64) -> [u8; 4] {
        GROUPS[few as usize % GROUPS.len()]
    }

    #[inline(always)]
    pub(crate) fn lead(few: u64) -> ([u8; 4], u32) {
        let (text, count) = LEADS[few as usize];
        (text, count as u32)
    }
}

/// how many letters a number below a thousand has
#[derive(Clone, Copy)]
#[repr(u32)]
enum Count {
    One = 1,
    Two,
    Three,
}

static GROUPS: [[u8; 4]; 1024] = {
    let mut groups = [[0; 4]; 1024];
    let mut n = 0;
    while n < 1000 {
        use crate::proof::decimal::Printer;
        let [tens, ones] = Printer::<u8>::PAIRS[n % 100];
        let zeros = (n < 10) as u8 + (n < 100) as u8;
        groups[n] = [b'0' + (n / 100) as u8, tens, ones, 8 * zeros];
        n += 1;
    }
    groups
};

static LEADS: [([u8; 4], Count); 1000] = {
    let mut leads = [([0; 4], Count::One); 1000];
    let mut n = 0;
    while n < 1000 {
        let [a, b, c, zeros] = GROUPS[n];
        leads[n] = match zeros / 8 {
            0 => ([a, b, c, 0], Count::Three),
            1 => ([b, c, 0, 0], Count::Two),
            _ => ([c, 0, 0, 0], Count::One),
        };
        n += 1;
    }
    leads
};

#[inline(always)]
fn step(mass: u64, input: &[u8]) -> (u64, &[u8], bool) {
    let (few, count) = match input.first_chunk() {
        Some(letters) => Figures::word(*letters),
        None => {
            use crate::proof::range::Slice;
            let word = Slice::<16>::prefix(input).word(0) as u64;
            Figures::word(word.to_le_bytes())
        }
    };
    let mass = mass.wrapping_mul(Figures::TENS[count]).wrapping_add(few);
    (mass, input.get(count..).unwrap_or_default(), count == 8)
}

#[inline(always)]
const fn eight(digits: u64) -> u64 {
    let twos = digits.wrapping_mul(2561) >> 8 & 0x00ff_00ff_00ff_00ff;
    let fours = twos.wrapping_mul(6_553_601) >> 16 & 0x0000_ffff_0000_ffff;
    fours.wrapping_mul(42_949_672_960_001) >> 32
}
