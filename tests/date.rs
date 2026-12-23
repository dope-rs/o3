use o3::data;

fn parts(date: data::Date) -> (i32, u8, u8) {
    let (year, month, day) = date.split();
    (year, month.get().get(), day.get().get())
}

fn length(year: i32, month: u8) -> u8 {
    let is_long = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    [
        31,
        28 + u8::from(is_long),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ][usize::from(month) - 1]
}

const fn follow((year, month, day): (i32, u8, u8), last: u8) -> (i32, u8, u8) {
    match (month, day) {
        (12, 31) => (year + 1, 1, 1),
        (_, day) if day == last => (year, month + 1, 1),
        _ => (year, month, day + 1),
    }
}

#[test]
fn known() {
    for (day, (year, month, date)) in [
        (0, (1970, 1, 1)),
        (-1, (1969, 12, 31)),
        (10_957, (2000, 1, 1)),
        (11_016, (2000, 2, 29)),
        (47_540, (2100, 2, 28)),
        (47_541, (2100, 3, 1)),
        (2_932_896, (9999, 12, 31)),
        (-719_468, (0, 3, 1)),
        (-719_529, (-1, 12, 31)),
        (-2_440_588, (-4713, 11, 24)),
        (2_145_042_905, (5_874_897, 12, 31)),
        (i32::MIN, (-5_877_641, 6, 23)),
        (i32::MAX, (5_881_580, 7, 11)),
    ] {
        assert_eq!(parts(data::Date(day)), (year, month, date));
        assert_eq!(data::Date::new(year, month, date), Some(data::Date(day)));
    }
}

#[test]
fn walk() {
    let mut last = parts(data::Date(-800_001));
    for day in -800_000..800_000 {
        let next = parts(data::Date(day));
        let (year, month, date) = next;
        assert_eq!(next, follow(last, length(last.0, last.1)));
        assert_eq!(data::Date::new(year, month, date), Some(data::Date(day)));
        last = next;
    }
}

#[test]
fn wide() {
    for day in (i32::MIN..i32::MAX).step_by(997) {
        let (year, month, date) = parts(data::Date(day));
        assert_eq!(data::Date::new(year, month, date), Some(data::Date(day)));
    }
}

#[test]
fn real() {
    for year in [
        -5_877_640, -4713, -4, 0, 1900, 2000, 2023, 2024, 2100, 5_881_579,
    ] {
        for (month, day) in (0..=u16::MAX).map(|both| ((both >> 8) as u8, both as u8)) {
            let is_real = (1..=12).contains(&month) && (1..=length(year, month)).contains(&day);
            let date = data::Date::new(year, month, day);
            assert_eq!(date.map(parts), is_real.then_some((year, month, day)));
        }
    }
    for (year, month, day, is_known) in [
        (-5_877_641, 6, 22, false),
        (-5_877_641, 6, 23, true),
        (5_881_580, 7, 11, true),
        (5_881_580, 7, 12, false),
        (i32::MIN, 1, 1, false),
        (i32::MAX, 12, 31, false),
    ] {
        let date = data::Date::new(year, month, day);
        assert_eq!(date.map(parts), is_known.then_some((year, month, day)));
    }
}
