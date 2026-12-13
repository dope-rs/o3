use std::time::Duration;

use o3::base::time::{Nanos, Offset, Positive, Shift, Unix};

#[test]
fn checks_unix_arithmetic() {
    let step = Positive::try_new(Duration::from_nanos(500))
        .expect("positive step")
        .get();
    let origin = Unix::<Nanos>::ZERO;
    assert_eq!(Unix::<Nanos>::new(1_999_000_000).floor_secs().ticks(), 1);
    let last = Unix::new(u64::MAX);
    let span = Duration::from_nanos(u64::MAX);
    assert_eq!(Unix::new(1_500).try_add(step), Ok(Unix::new(2_000)));
    assert_eq!(Unix::new(500).try_sub(step), Ok(origin));
    for (duration, end) in [(Duration::ZERO, origin), (span, last)] {
        assert_eq!(origin.try_add(duration), Ok(end));
        assert_eq!(end.try_sub(duration), Ok(origin));
    }
    let unit = Duration::from_nanos(1);
    for (at, shift) in [(last, last.try_add(unit)), (origin, origin.try_sub(unit))] {
        assert_eq!(shift, Err(Shift::Range(Offset { at, duration: unit })));
    }
    for duration in [span + unit, Duration::MAX] {
        let offset = Offset {
            at: origin,
            duration,
        };
        assert_eq!(origin.try_add(duration), Err(Shift::Scale(offset)));
        assert_eq!(origin.try_sub(duration), Err(Shift::Scale(offset)));
    }
}
