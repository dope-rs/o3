const ZERO: u64 = 0x3030_3030_3030_3030;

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
        let word = u64::from_le_bytes(letters) ^ ZERO;
        let bits = other(word).trailing_zeros() & 0x78;
        (eight(word.unbounded_shl(64 - bits)), bits as usize / 8)
    }

    /// the digits in front of a text, eight at the most: their number, and how many
    ///
    /// ```
    /// use o3::proof::decimal::Figures;
    ///
    /// assert_eq!(Figures::front(b"80\r\n"), (80, 2));
    /// ```
    #[inline(always)]
    pub fn front(text: &[u8]) -> (u64, usize) {
        match text.first_chunk() {
            Some(letters) => Self::word(*letters),
            None => last(text),
        }
    }

    /// the digits of a number below a thousand, zeros in front
    ///
    /// ```
    /// use o3::proof::decimal::Figures;
    ///
    /// assert_eq!([7, 42, 999].map(Figures::three), [*b"007", *b"042", *b"999"]);
    /// ```
    #[inline(always)]
    pub const fn three(few: u64) -> [u8; 3] {
        let [hundreds, tens, ones, _] = GROUPS[few as usize % GROUPS.len()];
        [hundreds, tens, ones]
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
    let (few, count) = Figures::front(input);
    let mass = mass.wrapping_mul(Figures::TENS[count]).wrapping_add(few);
    (mass, input.get(count..).unwrap_or_default(), count == 8)
}

/// a text of less than eight letters, one after the other
#[inline(always)]
fn last(text: &[u8]) -> (u64, usize) {
    let mut mass = 0;
    for (count, letter) in text.iter().enumerate() {
        let digit = u32::from(*letter).wrapping_sub(b'0'.into());
        if digit > 9 {
            return (mass.into(), count);
        }
        mass = 10 * mass + digit;
    }
    (mass.into(), text.len())
}

/// marks the places of a word that hold no digit
#[inline(always)]
const fn other(digits: u64) -> u64 {
    (digits | digits.wrapping_add(0x0606_0606_0606_0606)) & 0xf0f0_f0f0_f0f0_f0f0
}

#[inline(always)]
const fn eight(digits: u64) -> u64 {
    let twos = digits.wrapping_mul(2561) >> 8 & 0x00ff_00ff_00ff_00ff;
    let fours = twos.wrapping_mul(6_553_601) >> 16 & 0x0000_ffff_0000_ffff;
    fours.wrapping_mul(42_949_672_960_001) >> 32
}
