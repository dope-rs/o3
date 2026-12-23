use crate::proof::outcome;

/// a byte as `%` and two hexadecimal digits (RFC 3986)
///
/// ```
/// use o3::data::bytes::text::Percent;
///
/// const FORM: u128 = !(1 << b'%' | 1 << b'+');
/// let mut out = Vec::new();
/// assert!(Percent::decode::<FORM>(b"a+b%2Bc", &mut out).is_ok());
/// assert_eq!(out, b"a b+c");
/// ```
pub enum Percent {}

impl Percent {
    /// the byte of the two digits in front, which the input leaves behind
    pub fn take(input: &mut &[u8]) -> Result<u8, outcome::Dry> {
        use crate::data::bytes::scan::Hex;
        let Some((digits, rest)) = input.split_first_chunk() else {
            return Err(outcome::Dry);
        };
        let Ok(byte) = Hex::pair(*digits) else {
            return Err(outcome::Dry);
        };
        *input = rest;
        Ok(byte)
    }

    /// appends what the text means, `+` is a space where `PLAIN` leaves it out
    pub fn decode<const PLAIN: u128>(
        text: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<(), outcome::Errant<usize>> {
        const { assert!(PLAIN >> b'%' & 1 == 0, "`%` is never plain") }
        let len = out.len();
        out.reserve(text.len());
        let mut rest = text;
        loop {
            use crate::data::bytes::scan::Class;
            let run;
            (run, rest) = Class::<PLAIN, false>::cut(rest);
            out.extend_from_slice(run);
            let at = text.len() - rest.len();
            let Some(mark) = rest.split_off_first() else {
                return Ok(());
            };
            out.push(match *mark {
                b'%' => match Self::take(&mut rest) {
                    Ok(byte) => byte,
                    Err(outcome::Dry) => {
                        out.truncate(len);
                        return Err(outcome::Errant(at));
                    }
                },
                b'+' => b' ',
                byte => byte,
            });
        }
    }
}
