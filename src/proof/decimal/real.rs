/// a float in the fewest digits that mean it
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Real {
    minus: bool,
    mass: u64,
    power: i32,
}

const LEAST: i32 = -292;
const MOST: i32 = 324;
const COUNT: usize = (MOST - LEAST + 1) as usize;
const LIMBS: usize = 20;

static POWERS: [u128; COUNT] = {
    let mut powers = [0; COUNT];
    let mut wide = [0; LIMBS];
    wide[0] = 1;
    let mut power = 0;
    while power <= MOST {
        powers[(power - LEAST) as usize] = top(&wide);
        let mut carry = 0;
        let mut at = 0;
        while at < LIMBS {
            let sum = wide[at] as u128 * 10 + carry;
            wide[at] = sum as u64;
            carry = sum >> 64;
            at += 1;
        }
        power += 1;
    }
    let mut wide = [0; LIMBS];
    wide[LIMBS - 1] = 1 << 63;
    let mut power = -1;
    while power >= LEAST {
        let mut rest = 0;
        let mut at = LIMBS;
        while at > 0 {
            at -= 1;
            let part = rest << 64 | wide[at] as u128;
            wide[at] = (part / 10) as u64;
            rest = part % 10;
        }
        powers[(power - LEAST) as usize] = top(&wide) | 1;
        power -= 1;
    }
    powers
};

const fn top(wide: &[u64; LIMBS]) -> u128 {
    let mut high = LIMBS - 1;
    while wide[high] == 0 {
        high -= 1;
    }
    let shift = wide[high].leading_zeros();
    let mut word = 0;
    let mut at = 0;
    while at < 3 {
        let limb = if at <= high { wide[high - at] } else { 0 } as u128;
        word |= if at == 2 {
            limb << shift >> 64
        } else {
            limb << (64 * (1 - at) as u32) << shift
        };
        at += 1;
    }
    let mut is_exact = high < 2 || (wide[high - 2] << shift) == 0;
    let mut below = 0;
    while high >= 3 && below <= high - 3 {
        is_exact = is_exact && wide[below] == 0;
        below += 1;
    }
    if is_exact { word } else { word + 1 }
}

impl Real {
    #[inline(always)]
    pub(crate) const fn split(self) -> (bool, u64, i32) {
        (self.minus, self.mass, self.power)
    }

    #[inline]
    pub fn double(value: f64) -> Option<Self> {
        let bits = value.to_bits();
        let (part, level) = (bits & ((1 << 52) - 1), (bits >> 52 & 0x7ff) as i32);
        if level == 0x7ff {
            return None;
        }
        let (mass, power) = shortest(part, level, 52, 1075);
        let minus = value.is_sign_negative();
        Some(Self { minus, mass, power })
    }

    #[inline]
    pub fn single(value: f32) -> Option<Self> {
        let bits = value.to_bits();
        let (part, level) = (bits & ((1 << 23) - 1), (bits >> 23 & 0xff) as i32);
        if level == 0xff {
            return None;
        }
        let (mass, power) = shortest(part.into(), level, 23, 150);
        let minus = value.is_sign_negative();
        Some(Self { minus, mass, power })
    }
}

#[inline(always)]
fn shortest(part: u64, level: i32, width: u32, bias: i32) -> (u64, i32) {
    if part == 0 && level == 0 {
        return (0, 0);
    }
    let is_edge = part == 0 && level > 1;
    let (mass, power) = if level == 0 {
        (part, 1 - bias)
    } else {
        (part | 1 << width, level - bias)
    };
    let tens = (power * 1_262_611 - if is_edge { 524_031 } else { 0 }) >> 22;
    let shift = power + ((-tens * 1_741_647) >> 19) + 1;
    let scale = POWERS[(-tens - LEAST) as usize];
    let odd = mass & 1;
    let four = mass << 2;
    let low = scaled(scale, (four - 2 + u64::from(is_edge)) << shift) + odd;
    let middle = scaled(scale, four << shift);
    let high = scaled(scale, (four + 2) << shift) - odd;
    let digits = middle >> 2;
    let few = digits / 10;
    let (is_low, is_high) = (low <= 40 * few, 40 * few + 40 <= high);
    if digits >= 10 && is_low != is_high {
        return strip(few + u64::from(is_high), tens + 1);
    }
    let (is_low, is_high) = (low <= 4 * digits, 4 * digits + 4 <= high);
    let is_up = if is_low != is_high {
        is_high
    } else {
        middle & 3 > 2 || middle & 3 == 2 && digits & 1 == 1
    };
    strip(digits + u64::from(is_up), tens)
}

#[inline(always)]
const fn scaled(scale: u128, mass: u64) -> u64 {
    let low = (scale as u64 as u128 * mass as u128) >> 64;
    let high = (scale >> 64) * mass as u128 + low;
    (high >> 64) as u64 | (high as u64 > 1) as u64
}

#[inline(always)]
const fn strip(mut mass: u64, mut power: i32) -> (u64, i32) {
    if mass.is_multiple_of(100_000_000) {
        mass /= 100_000_000;
        power += 8;
    }
    if mass.is_multiple_of(10_000) {
        mass /= 10_000;
        power += 4;
    }
    if mass.is_multiple_of(100) {
        mass /= 100;
        power += 2;
    }
    if mass.is_multiple_of(10) {
        mass /= 10;
        power += 1;
    }
    (mass, power)
}
