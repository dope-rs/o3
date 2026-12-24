use crate::proof::range;
use std::num;

type Month = range::Fitted<num::NonZeroU8, range::Degree<12>>;
type Day = range::Fitted<num::NonZeroU8, range::Degree<31>>;

const SPAN: i64 = 146_097;
const ERAS: i64 = 14_700;
const START: i64 = ERAS * SPAN + 719_468;

/// the days since the first of January 1970
///
/// ```
/// use o3::data::Date;
///
/// assert_eq!(Date::new(2024, 2, 29), Some(Date(19_782)));
/// assert_eq!(Date::new(2023, 2, 29), None);
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Date(pub i32);

impl Date {
    pub fn new(year: i32, month: u8, day: u8) -> Option<Self> {
        const EVERY: u8 = 28;
        if !matches!(month, 1..=12) {
            return None;
        }
        let year = i64::from(year) + ERAS * 400 - i64::from(month <= 2);
        let march = i64::from((month + 9) % 12);
        let ordinal = (153 * march + 2) / 5 + i64::from(day) - 1;
        let days = 365 * year + year / 4 - year / 100 + year / 400 + ordinal - START;
        let date = Self(i32::try_from(days).ok()?);
        let is_real = matches!(day, 1..=EVERY) || date.split().2.get().get() == day;
        is_real.then_some(date)
    }

    pub fn split(self) -> (i32, Month, Day) {
        let quarters = (i64::from(self.0) + START) as usize * 4 + 3;
        let within = (quarters % SPAN as usize) | 3;
        let march = within % 1_461 / 4 * 5 + 2;
        let month = march / 153 + 2;
        let year = quarters / SPAN as usize * 100 + within / 1_461 + month / 12;
        (
            (year as i64 - ERAS * 400) as i32,
            range::Degree::ordinal::<12, 1>(month),
            range::Degree::ordinal::<153, 5>(march),
        )
    }
}
