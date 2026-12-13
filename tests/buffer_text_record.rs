pub mod common;

use common::buffer::domain::Capacity;
use o3::buffer::{bytes::bounded::Text, resident::AllocError, storage::text::packed::Record};

#[test]
fn retains_record_fields() {
    let last = "x".repeat(255);
    let fields = ["", "é", &last].map(|part| Text::try_str(part).expect("bounded text"));
    let prefix = &[0xfe, 0];
    let tail = &[0xff, 0];
    Capacity(264).scope(|budget| {
        let budget = budget.any();
        let hold = budget.try_charge(1).expect("hold");
        let Err(AllocError::Budget(error)) = Record::try_copy(budget, prefix, fields, tail) else {
            panic!("budget")
        };
        let (need, room) = error.into_parts();
        assert_eq!((need.get(), room), (264, 263));
        drop(hold);
        let record = Record::try_copy(budget, prefix, fields, tail).expect("one allocation");
        assert_eq!(record.offsets(), &[2, 3, 6]);
        assert_eq!(&record.as_slice()[..7], &[0xfe, 0, 0, 2, 0xc3, 0xa9, 255]);
        assert_eq!(record.tail(), tail);
        assert_eq!(record.field::<0>().as_str(), "");
        assert_eq!(record.field::<2>().as_str(), last);
        let at = record.field::<1>().as_str().as_ptr();
        let field = record.try_field::<1>().expect("retain");
        drop(record);
        let kept = field.try_clone().expect("clone");
        drop(field);
        assert_eq!(kept.as_str(), "é");
        assert_eq!(kept.as_str().as_ptr(), at);
        assert_eq!(budget.resident(), 264);
        drop(kept);
        assert_eq!(budget.resident(), 0);
    });
}
