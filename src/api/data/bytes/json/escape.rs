use crate::data::bytes::{scan, write::swap};

pub enum Escape {}

/// a letter behind the backslash and the byte it stands for
const LETTERS: [(u8, u8); 7] = [
    (b'"', b'"'),
    (b'\\', b'\\'),
    (b'b', 0x08),
    (b't', b'\t'),
    (b'n', b'\n'),
    (b'f', 0x0c),
    (b'r', b'\r'),
];

static READ: [u8; 256] = {
    let mut read = [0; 256];
    let mut at = 0;
    while at < LETTERS.len() {
        read[LETTERS[at].0 as usize] = LETTERS[at].1;
        at += 1;
    }
    read[b'/' as usize] = b'/';
    read
};

/// what a string of JSON says for a byte that may not stand in it
static WORDS: swap::Table<{ scan::CLEAN }> = {
    let mut words = [[0; 8]; 256];
    let mut byte = 0;
    while byte < 0x20 {
        use crate::proof::decimal::Printer;
        let [high, low] = Printer::hex(byte as u8);
        words[byte] = [b'\\', b'u', b'0', b'0', high, low, 0, 6];
        byte += 1;
    }
    let mut at = 0;
    while at < LETTERS.len() {
        let (letter, byte) = LETTERS[at];
        words[byte as usize] = [b'\\', letter, 0, 0, 0, 0, 0, 2];
        at += 1;
    }
    swap::Table::told(words)
};

impl Escape {
    pub(in crate::data::bytes) const WORDS: &swap::Table<{ scan::CLEAN }> = &WORDS;

    /// the letter, and how many bytes behind the backslash spell it
    pub fn read(tail: &[u8]) -> Option<(char, usize)> {
        let byte = *tail.first()?;
        match READ[usize::from(byte)] {
            0 if byte == b'u' => unicode(tail),
            0 => None,
            letter => Some((char::from(letter), 1)),
        }
    }
}

fn unicode(tail: &[u8]) -> Option<(char, usize)> {
    const UNIT: usize = 5;
    let first = unit(tail)?;
    if let Some(letter) = char::from_u32(first.into()) {
        return Some((letter, UNIT));
    }
    let second = unit(tail[UNIT..].strip_prefix(br"\")?)?;
    let letter = char::decode_utf16([first, second]).next()?.ok()?;
    Some((letter, 2 * UNIT + 1))
}

fn unit(tail: &[u8]) -> Option<u16> {
    use crate::data::bytes::scan::Hex;
    let digits = tail.strip_prefix(b"u")?;
    Hex::word(digits.first_chunk()?)
}
