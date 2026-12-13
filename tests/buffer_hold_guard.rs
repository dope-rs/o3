pub mod common;

use std::mem::MaybeUninit;

use common::buffer::domain::Capacity;
use o3::{
    buffer::{
        bytes::bounded::Value,
        hold::{self, limits::Bound},
        resident,
        storage::Shared,
    },
    mem::slot,
};

#[test]
fn keeps_guarded_suffix() {
    Capacity(1).scope(|budget| {
        let budget = budget.any();
        let guard = resident::Exact::try_slices(budget, [b"g"]).expect("one credit");
        let bytes = Shared::try_copy(b"abcdef").expect("source");
        let origin = bytes.as_ref().as_ptr();
        let mut bytes = Value::try_new(bytes)
            .map_err(|error| error.into_parts().1)
            .expect("bounded source");
        let first = hold::raw::Selected::bounded(&mut bytes).expect("nonempty source");
        assert_eq!(
            first
                .consume_max(0)
                .continue_value()
                .expect("unchanged")
                .source()
                .as_ref(),
            b"abcdef"
        );
        let mut cursor = hold::raw::Guarded::new(bytes, guard);
        let selected = hold::raw::Selected::try_new(&mut cursor)
            .expect("admitted")
            .expect("nonempty")
            .consume_max(2)
            .continue_value()
            .expect("suffix");
        let view = selected.view().into_storage();
        assert_eq!(view.as_slice(), b"cdef");
        let part = view.try_get(1..3).expect("interior");
        let mut place = MaybeUninit::<Shared<hold::Owner<'_>>>::uninit();
        let vacant = hold::raw::Retain::try_share(
            part,
            budget,
            Bound::new(2),
            slot::Vacant::new(&mut place),
        )
        .expect("probe")
        .break_value()
        .expect("original allocation exceeds limit");
        let retained = hold::raw::Retain::try_retain(part, budget, vacant)
            .expect("share same allocation")
            .into_inner();
        let tail = selected.consume_max(4).break_value().expect("complete");
        assert_eq!(tail.as_ref(), b"cdef");
        assert_eq!(budget.resident(), 1);
        drop(cursor);
        assert_eq!(budget.resident(), 0);
        assert_eq!(retained.as_ref(), b"de");
        assert_eq!(retained.as_ref().as_ptr(), origin.wrapping_add(3));
    });
}
