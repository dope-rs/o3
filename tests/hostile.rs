pub mod common;

const ROUNDS: usize = 200_000;
const SPACES: [&str; 6] = ["", "", "", " ", "\n", "\t\r "];
const LEAVES: [&str; 13] = [
    "true",
    "false",
    "null",
    "0",
    "-0",
    "12",
    "3.25",
    "1e9",
    "-7E-3",
    "0.0e+12",
    "18446744073709551616",
    "[]",
    "{ }",
];
const LETTERS: [&str; 11] = [
    "a",
    "plain, and longer than sixteen",
    "é",
    "🦀",
    "\\n",
    "\\u00e9",
    "\\ud83d\\ude00",
    "\\\\",
    "\\\"",
    "/",
    "\\/",
];

/// reads JSON by the letter of RFC 8259, one byte after the other
struct Judge<'a>(&'a [u8]);

impl Judge<'_> {
    fn is_in(&mut self, set: &[u8]) -> bool {
        let is_there = self.0.first().is_some_and(|byte| set.contains(byte));
        self.0 = &self.0[usize::from(is_there)..];
        is_there
    }

    fn is_run(&mut self, set: &[u8]) -> bool {
        let is_there = self.is_in(set);
        while self.is_in(set) {}
        is_there
    }

    fn is_number(&mut self) -> bool {
        self.is_in(b"-");
        let is_whole = self.is_in(b"0") || self.is_run(b"0123456789");
        let is_part = !self.is_in(b".") || self.is_run(b"0123456789");
        if is_whole && is_part && self.is_in(b"eE") {
            self.is_in(b"+-");
            return self.is_run(b"0123456789");
        }
        is_whole && is_part
    }

    fn unit(&mut self) -> Option<u32> {
        let (digits, rest) = self.0.split_at_checked(4)?;
        self.0 = rest;
        digits.iter().try_fold(0, |unit, digit| {
            Some(unit << 4 | char::from(*digit).to_digit(16)?)
        })
    }

    fn is_letter(&mut self) -> bool {
        if !self.is_in(b"u") {
            return self.is_in(br#""\/bfnrt"#);
        }
        match self.unit() {
            Some(0xd800..0xdc00) => {
                self.is_in(b"\\") && self.is_in(b"u") && matches!(self.unit(), Some(0xdc00..0xe000))
            }
            unit => unit.is_some_and(|unit| !(0xdc00..0xe000).contains(&unit)),
        }
    }

    fn is_text(&mut self) -> bool {
        loop {
            match self.0.split_off_first() {
                Some(b'"') => return true,
                Some(b'\\') if !self.is_letter() => return false,
                Some(0..0x20) | None => return false,
                Some(_) => {}
            }
        }
    }

    fn is_list(&mut self, end: &[u8]) -> bool {
        self.is_run(b" \t\r\n");
        if self.is_in(end) {
            return true;
        }
        loop {
            if end == b"}" {
                self.is_run(b" \t\r\n");
                let is_name = self.is_in(b"\"") && self.is_text();
                self.is_run(b" \t\r\n");
                if !is_name || !self.is_in(b":") {
                    return false;
                }
            }
            if !self.is_value() {
                return false;
            }
            if self.is_in(end) {
                return true;
            }
            if !self.is_in(b",") {
                return false;
            }
        }
    }

    fn is_value(&mut self) -> bool {
        self.is_run(b" \t\r\n");
        let words = [&b"true"[..], b"false", b"null"];
        let is_value = if self.is_in(b"\"") {
            self.is_text()
        } else if self.is_in(b"[") {
            self.is_list(b"]")
        } else if self.is_in(b"{") {
            self.is_list(b"}")
        } else if let Some(rest) = words.iter().find_map(|word| self.0.strip_prefix(*word)) {
            self.0 = rest;
            true
        } else {
            self.is_number()
        };
        self.is_run(b" \t\r\n");
        is_value
    }
}

fn add(dice: &mut common::Dice, list: &[&str], out: &mut Vec<u8>) {
    out.extend_from_slice(list[dice.below(list.len())].as_bytes());
}

fn quote(dice: &mut common::Dice, out: &mut Vec<u8>) {
    add(dice, &SPACES, out);
    out.push(b'"');
    for _ in 0..dice.below(4) {
        add(dice, &LETTERS, out);
    }
    out.push(b'"');
    add(dice, &SPACES, out);
}

fn grow(dice: &mut common::Dice, deep: usize, out: &mut Vec<u8>) {
    match dice.below(if deep == 0 { 4 } else { 8 }) {
        0 | 1 => quote(dice, out),
        2 | 3 => {
            add(dice, &SPACES, out);
            add(dice, &LEAVES, out);
        }
        kind => {
            let is_map = kind % 2 == 0;
            out.push(if is_map { b'{' } else { b'[' });
            for at in 0..1 + dice.below(3) {
                if at != 0 {
                    out.push(b',');
                }
                if is_map {
                    quote(dice, out);
                    out.push(b':');
                }
                grow(dice, deep - 1, out);
            }
            out.push(if is_map { b'}' } else { b']' });
        }
    }
    add(dice, &SPACES, out);
}

fn spoil(dice: &mut common::Dice, text: &mut Vec<u8>) {
    const BYTES: &[u8] = b"[]{}\",:\\/u0d8e.+-19tfn=% \n\0\x1f\x7f\x80\xbf\xc3\xed\xf0\xff";
    for _ in 0..[0, 0, 1, 1, 2, 3][dice.below(6)] {
        let at = dice.below(text.len() + 1);
        let byte = BYTES[dice.below(BYTES.len())];
        match (dice.below(5), text.get_mut(at)) {
            (0, _) => text.truncate(at),
            (1, _) | (_, None) => text.insert(at, byte),
            (2, Some(_)) => {
                text.remove(at);
            }
            (_, Some(place)) => *place = byte,
        }
    }
}

#[test]
fn json() {
    let mut dice = common::Dice::default();
    let mut seen = [0; 3];
    for _ in 0..ROUNDS {
        use o3::data::bytes::json::{Raw, Strings};
        use std::str::from_utf8;
        let mut text = Vec::new();
        if dice.below(4) == 0 {
            text.push(b'[');
            for at in 0..dice.below(4) {
                text.extend_from_slice(&b","[..at.min(1)]);
                quote(&mut dice, &mut text);
            }
            text.push(b']');
        } else {
            grow(&mut dice, 4, &mut text);
        }
        spoil(&mut dice, &mut text);
        let mut judge = Judge(&text);
        let is_right = from_utf8(&text).is_ok() && judge.is_value() && judge.0.is_empty();
        let shown = text.escape_ascii();
        assert_eq!(Raw::new(text.as_slice()).is_ok(), is_right, "{shown}");
        let (mut judge, mut bare) = (Judge(&text), Vec::new());
        while let Some(byte) = judge.0.split_off_first() {
            if *byte != b'"' || !judge.is_text() {
                bare.push(*byte);
            }
        }
        let lists = bare.iter().filter(|byte| **byte == b'[').count();
        let is_list =
            is_right && lists == 1 && bare.iter().all(|byte| b"[], \t\r\n".contains(byte));
        let list = Strings::read(text.as_slice());
        assert_eq!(list.is_ok(), is_list, "{shown}");
        seen[usize::from(is_right) + usize::from(is_list)] += 1;
    }
    assert!(seen.iter().all(|seen| *seen > ROUNDS / 16), "{seen:?}");
}

#[test]
fn percent() {
    const FORM: u128 = !(1 << b'%' | 1 << b'+' | 1 << b'&');
    const PARTS: [&str; 10] = [
        "%41",
        "%2f",
        "%2F",
        "%c3%A9",
        "%",
        "%4",
        "+",
        "&",
        "é",
        "plain, and longer than sixteen",
    ];
    let mut dice = common::Dice::default();
    let mut seen = [0; 2];
    for _ in 0..ROUNDS {
        use o3::{data::bytes::text::Percent, proof::outcome::Errant};
        let mut text = Vec::new();
        for _ in 0..dice.below(6) {
            add(&mut dice, &PARTS, &mut text);
        }
        spoil(&mut dice, &mut text);
        let (mut want, mut wrong, mut at) = (b"<".to_vec(), None, 0);
        while at < text.len() {
            let hex = |byte: &u8| char::from(*byte).to_digit(16);
            let digits = text.get(at + 1..at + 3).unwrap_or_default();
            match (text[at], digits) {
                (b'%', [high, low]) if hex(high).is_some() && hex(low).is_some() => {
                    let value = hex(high).zip(hex(low)).map(|(high, low)| high << 4 | low);
                    want.extend(value.map(|value| value as u8));
                    at += 2;
                }
                (b'%', _) => {
                    wrong = Some(at);
                    want.truncate(1);
                    break;
                }
                (byte, _) => want.push(if byte == b'+' { b' ' } else { byte }),
            }
            at += 1;
        }
        let mut out = b"<".to_vec();
        let done = Percent::decode::<FORM>(&text, &mut out);
        let shown = text.escape_ascii();
        assert_eq!(done, wrong.map_or(Ok(()), |at| Err(Errant(at))), "{shown}");
        assert_eq!(out, want, "{shown}");
        seen[usize::from(wrong.is_none())] += 1;
    }
    assert!(seen.iter().all(|seen| *seen > ROUNDS / 8), "{seen:?}");
}

#[test]
fn base64() {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut dice = common::Dice::default();
    let mut seen = [0; 2];
    for _ in 0..ROUNDS {
        use o3::{data::bytes::text::Base64, proof::outcome::Diverge};
        let mut text: Vec<u8> = (0..4 * dice.below(6))
            .map(|_| LETTERS[dice.below(64)])
            .collect();
        if let Some([.., c, d]) = text.last_chunk_mut::<4>() {
            match dice.below(4) {
                0 => [*c, *d] = [LETTERS[4 * dice.below(16)], b'='],
                1 => [*c, *d] = [b'='; 2],
                _ => {}
            }
        }
        spoil(&mut dice, &mut text);
        let (mut want, mut wrong) = (Vec::new(), None);
        for (at, four) in text.chunks(4).enumerate() {
            let is_last = 4 * at + four.len() == text.len();
            let blanks = four.iter().rev().take_while(|byte| **byte == b'=').count();
            let bits = four[..four.len() - blanks].iter().map(|letter| {
                let place = LETTERS.iter().position(|other| other == letter);
                Some(place? as u32)
            });
            let bits = bits.collect::<Option<Vec<_>>>().filter(|_| four.len() == 4);
            let is_right = bits.as_ref().is_some_and(|bits| match bits.as_slice() {
                [_, last] => is_last && last % 16 == 0,
                [_, _, last] => is_last && last % 4 == 0,
                bits => bits.len() == 4,
            });
            if !is_right {
                wrong = Some(4 * at);
                want.clear();
                break;
            }
            let bits = bits.unwrap_or_default();
            let word = bits.iter().fold(0, |word, bits| word << 6 | bits) << (6 * blanks);
            want.extend_from_slice(&word.to_be_bytes()[1..4 - blanks]);
        }
        let mut room = [0; 32];
        let found = match Base64::decode(&text, &mut room) {
            Ok(bytes) => Ok(&*bytes),
            Err(Diverge::Lesser(at)) => Err(Some(at)),
            Err(Diverge::Above(_)) => panic!("a room of 32"),
        };
        let want = wrong.map_or(Ok(&*want), |at| Err(Some(at)));
        assert_eq!(found, want, "{}", text.escape_ascii());
        seen[usize::from(wrong.is_none())] += 1;
    }
    assert!(seen.iter().all(|seen| *seen > ROUNDS / 8), "{seen:?}");
}

#[test]
fn fields() {
    let mut dice = common::Dice::default();
    for _ in 0..ROUNDS {
        use o3::data::bytes::{scan::ALL, text::Clean};
        use std::array::from_fn;
        let words: [u64; 5] = from_fn(|_| dice.word());
        let text = words.map(u64::to_le_bytes).concat();
        let text: Vec<u8> = text[..dice.below(41)]
            .iter()
            .map(|byte| b"aaaaaaaaaaa//?\x80\0"[usize::from(byte % 16)])
            .collect();
        let text = text.as_slice();
        let mut fields = Clean::scan::<{ ALL & !(1 << b'/' | 1) }>(text);
        let mut start = 0;
        loop {
            use o3::data::bytes::text::Split;
            let end = text[start..]
                .iter()
                .position(|byte| matches!(byte, 0 | b'/'));
            match (fields.step(), end) {
                (Split::More(stop, rest), Some(end)) => {
                    let (head, at) = rest.head();
                    assert_eq!((head.bytes(), at), (&text[start..start + end], start));
                    assert_eq!((stop, text[start + end]), (b'/', b'/'));
                    start += end + 1;
                    fields = rest;
                }
                (Split::Nul(at), Some(end)) => {
                    assert_eq!((at, text[at]), (start + end, 0));
                    break;
                }
                (Split::Last(whole, at), None) => {
                    assert_eq!((whole.bytes(), at), (text, start));
                    break;
                }
                _ => panic!("{}", text.escape_ascii()),
            }
        }
    }
}
