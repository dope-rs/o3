use crate::proof::decimal;

/// the letters of a number, for a constant
#[derive(Debug)]
pub struct Number {
    digits: [u8; decimal::Printer::<usize>::LIMIT],
    start: u8,
}

impl Number {
    pub const fn literal(mut value: usize) -> Self {
        let mut digits = [0; decimal::Printer::<usize>::LIMIT];
        let mut spare = digits.as_mut_slice();
        while let [rest @ .., digit] = spare {
            *digit = b'0' + (value % 10) as u8;
            spare = rest;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        let start = spare.len() as u8;
        Self { digits, start }
    }

    pub const fn as_str(&self) -> &str {
        let digits = self.digits.split_at(self.start as usize).1;
        // SAFETY: Number contains only ASCII decimal digits
        unsafe {
            use std::str::from_utf8_unchecked;
            from_utf8_unchecked(digits)
        }
    }
}
