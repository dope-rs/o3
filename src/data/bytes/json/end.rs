use crate::{
    data::bytes::{json, scan},
    proof::range,
};

type Ahead<'a> = scan::Ahead<'a, { scan::CLEAN }>;
type Read = Result<usize, json::Fault>;

/// the place behind something whole that a text of JSON says
///
/// ```
/// use o3::data::bytes::json::{Cause, End, Fault};
///
/// let text = b"[-1.5e3, nul]";
/// assert_eq!(End::number(text, 1).map(End::get), Ok(7));
/// assert_eq!(End::word(text, 9), Err(Fault { at: 12, cause: Cause::Byte }));
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct End(usize);

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Place {
    Root = 0,
    List = b']',
    Map = b'}',
}

impl End {
    #[inline]
    pub const fn get(self) -> usize {
        self.0
    }

    /// the value at `at`, whose lists and maps lie at most `room` deep
    pub fn value(
        ahead: &mut Ahead<'_>,
        at: usize,
        room: range::Fitted<usize, range::Degree<{ json::DEPTH }>>,
    ) -> Result<Self, json::Fault> {
        let text = ahead.as_bytes();
        let mut at = at.min(text.len());
        let mut place = Place::Root;
        let mut maps = 0u128;
        let limit = room.get();
        let mut room = limit;
        loop {
            if place == Place::Map {
                at = take(text, b'"', at)?;
                at = string(ahead, at)?;
                at = take(text, b':', at)?;
            }
            at = solid(text, at);
            match peek(text, at) {
                b'"' => at = string(ahead, at + 1)?,
                b'-' | b'0'..=b'9' => Self(at) = Self::number(text, at)?,
                open @ (b'{' | b'[') => {
                    if room == 0 {
                        let cause = json::Cause::Depth;
                        return Err(json::Fault { at, cause });
                    }
                    room -= 1;
                    place = if open == b'{' {
                        Place::Map
                    } else {
                        Place::List
                    };
                    maps = maps << 1 | u128::from(place == Place::Map);
                    at = solid(text, at + 1);
                    if text.get(at) != Some(&(place as u8)) {
                        continue;
                    }
                }
                _ => Self(at) = Self::word(text, at)?,
            }
            loop {
                match text.get(at) {
                    _ if room == limit => return Ok(Self(at)),
                    Some(b',') => break,
                    Some(byte) if *byte == place as u8 => {
                        maps >>= 1;
                        place = match maps & 1 {
                            0 => Place::List,
                            _ => Place::Map,
                        };
                        room += 1;
                        at += 1;
                    }
                    Some(b' ' | b'\t' | b'\n' | b'\r') => at = solid(text, at),
                    _ => return Err(json::Fault::odd(text, at)),
                }
            }
            at += 1;
        }
    }

    /// a list of strings, from the front of the text
    pub(super) fn strings(ahead: &mut Ahead<'_>) -> Result<Self, json::Fault> {
        let text = ahead.as_bytes();
        let mut at = solid(text, take(text, b'[', 0)?);
        if text.get(at) == Some(&b']') {
            return Ok(Self(at + 1));
        }
        loop {
            at = take(text, b'"', at)?;
            at = solid(text, string(ahead, at)?);
            match text.get(at) {
                Some(b',') => at += 1,
                Some(b']') => return Ok(Self(at + 1)),
                _ => return Err(json::Fault::odd(text, at)),
            }
        }
    }

    /// `true`, `false` or `null`
    #[inline]
    pub fn word(text: &[u8], at: usize) -> Result<Self, json::Fault> {
        const TRUE: u32 = u32::from_le_bytes(*b"true");
        const FALSE: u32 = u32::from_le_bytes(*b"fals");
        const NULL: u32 = u32::from_le_bytes(*b"null");
        let four = text.get(at..).and_then(<[u8]>::first_chunk);
        match four.map_or(0, |four| u32::from_le_bytes(*four)) {
            TRUE | NULL => Ok(Self(at + 4)),
            FALSE if peek(text, at + 4) == b'e' => Ok(Self(at + 5)),
            _ => Err(half(text, at)),
        }
    }

    pub fn number(text: &[u8], at: usize) -> Result<Self, json::Fault> {
        let bad = |at| json::Fault::new(text, at, json::Cause::Number);
        let start = at + usize::from(peek(text, at) == b'-');
        let mut end = digits(text, start).ok_or_else(|| bad(start))?;
        if peek(text, start) == b'0' && end != start + 1 {
            return Err(bad(start + 1));
        }
        if peek(text, end) == b'.' {
            let from = end + 1;
            end = digits(text, from).ok_or_else(|| bad(from))?;
        }
        if let b'e' | b'E' = peek(text, end) {
            let has_sign = matches!(peek(text, end + 1), b'+' | b'-');
            let from = end + 1 + usize::from(has_sign);
            end = digits(text, from).ok_or_else(|| bad(from))?;
        }
        Ok(Self(end))
    }

    /// nothing but blanks stands behind it
    pub(super) fn over(self, text: &[u8]) -> Result<(), json::Fault> {
        let at = solid(text, self.0);
        if at < text.len() {
            return Err(json::Fault::odd(text, at));
        }
        Ok(())
    }
}

#[inline]
fn peek(text: &[u8], at: usize) -> u8 {
    text.get(at).copied().unwrap_or_default()
}

#[inline]
fn solid(text: &[u8], at: usize) -> usize {
    if peek(text, at) > b' ' {
        at
    } else if peek(text, at + 1) > b' ' && peek(text, at) == b' ' {
        at + 1
    } else {
        blanks(text, at)
    }
}

#[inline(never)]
fn blanks(text: &[u8], mut at: usize) -> usize {
    while let Some(b' ' | b'\t' | b'\n' | b'\r') = text.get(at) {
        at += 1;
    }
    at
}

#[inline]
fn take(text: &[u8], want: u8, mut at: usize) -> Read {
    if text.get(at) != Some(&want) {
        at = blanks(text, at);
        if text.get(at) != Some(&want) {
            return Err(json::Fault::new(text, at, json::Cause::Byte));
        }
    }
    Ok(at + 1)
}

#[inline]
fn string(ahead: &mut Ahead<'_>, from: usize) -> Read {
    let end = from + ahead.cut(from).map_or(0, str::len);
    if peek(ahead.as_bytes(), end) == b'"' {
        Ok(end + 1)
    } else {
        spelled(ahead, end)
    }
}

fn spelled(ahead: &mut Ahead<'_>, mut at: usize) -> Read {
    let text = ahead.as_bytes();
    loop {
        match text.get(at..).unwrap_or_default() {
            [b'"', ..] => return Ok(at + 1),
            [] | [b'\\'] => {
                let cause = json::Cause::End;
                return Err(json::Fault::new(text, text.len(), cause));
            }
            [b'\\', tail @ ..] => {
                use crate::data::bytes::json::Escape;
                let Some((_, size)) = Escape::read(tail) else {
                    return Err(json::Fault::new(text, at, json::Cause::Escape));
                };
                at += 1 + size;
            }
            [byte, ..] if !byte.is_ascii() => ahead.widen().map_err(json::Fault::from)?,
            _ => return Err(json::Fault::new(text, at, json::Cause::Byte)),
        }
        at += ahead.cut(at).map_or(0, str::len);
    }
}

#[cold]
fn half(text: &[u8], at: usize) -> json::Fault {
    let rest = text.get(at..).unwrap_or_default();
    let words = [b"true".as_slice(), b"false", b"null"];
    let same = |word: &[u8]| {
        let pairs = word.iter().zip(rest);
        pairs.take_while(|(want, byte)| want == byte).count()
    };
    let same = words.map(same);
    let at = at + same[0].max(same[1]).max(same[2]);
    json::Fault::new(text, at, json::Cause::Byte)
}

#[inline]
fn digits(text: &[u8], from: usize) -> Option<usize> {
    let mut at = from;
    while let Some(eight) = text.get(at..).and_then(<[u8]>::first_chunk) {
        use crate::proof::decimal::Figures;
        let count = Figures::word(*eight).1;
        at += count;
        if count != 8 {
            return (at != from).then_some(at);
        }
    }
    while peek(text, at).is_ascii_digit() {
        at += 1;
    }
    (at != from).then_some(at)
}
