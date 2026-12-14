use std::{mem::MaybeUninit, num::NonZero};

use crate::common::buffer::domain::Capacity;
use o3::{
    buffer::{
        self, hold,
        resident::{self, staging},
        storage,
        write::Sink as _,
    },
    mem::slot,
};

#[test]
fn commits_selected_owner() {
    let plan = staging::Plan::new(4, 4).expect("warm stage");
    let layout = staging::Layout::new(2, plan, 1, 0).expect("two owners and one account");
    Capacity(layout.resident().get()).scope(|budget| {
        let pool = staging::Pool::<()>::try_account(budget.any(), layout).expect("staging pool");
        let mut stage = staging::Buf::try_from(&pool).expect("stage");
        let mut chunk = staging::Buf::try_from(&pool).expect("pending chunk");
        stage.write_slice(b"abcd").expect("stage fits");
        chunk.write_slice(b"1234").expect("chunk fits");
        let mut source = hold::raw::Duplex::new(stage);
        source.try_preserve((), NonZero::new(4)).expect("stage");
        assert!(matches!(source.try_receive(chunk), Ok(true)));

        let prefix = buffer::raw::Input::from(&mut source)
            .try_prefix::<4>(1, NonZero::new(3).expect("prefix"))
            .expect("staged interior");
        let pointer = prefix.view().as_slice().as_ptr();
        let mut out = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
        let retained =
            hold::raw::Retain::try_retain(prefix.view(), budget, slot::Vacant::new(&mut out))
                .expect("retained selection")
                .into_inner();
        prefix.commit();
        assert_eq!(source.as_ref(), b"d");
        buffer::raw::Input::from(&mut source)
            .try_prefix::<4>(0, NonZero::<usize>::MIN)
            .expect("final staged byte")
            .commit();
        assert!(source.try_prepare(false).expect("promote chunk"));
        let direct = buffer::raw::Input::from(&mut source)
            .try_prefix::<4>(0, NonZero::<usize>::MIN)
            .expect("direct prefix");
        assert_eq!(direct.view().as_slice(), b"1");
        let source = direct.commit();
        assert_eq!(source.as_ref(), b"234");
        assert!(source.stage.is_empty());
        assert_eq!(retained.as_ref(), b"bc");
        assert_eq!(retained.as_ref().as_ptr(), pointer);
    });
}
