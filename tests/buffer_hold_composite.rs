pub mod common;

use std::{mem::MaybeUninit, num::NonZero};

use common::buffer::domain::Capacity;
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
        source.choice = hold::raw::Choice::Staged {
            proof: (),
            pending: Some(chunk),
            target: Some(4),
        };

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
        let hold::raw::Choice::Staged {
            target: None,
            pending: Some(chunk),
            ..
        } = source.choice
        else {
            panic!("staged commit lost the pending chunk or kept the fulfilled target");
        };
        assert_eq!(chunk.as_ref(), b"1234");
        source.choice = hold::raw::Choice::Chunk {
            chunk,
            active: true,
        };
        let direct = buffer::raw::Input::from(&mut source)
            .try_prefix::<4>(0, NonZero::<usize>::MIN)
            .expect("direct prefix");
        assert_eq!(direct.view().as_slice(), b"1");
        let source = direct.commit();
        assert_eq!(source.as_ref(), b"234");
        assert_eq!(source.stage.as_ref(), b"d");
        assert_eq!(retained.as_ref(), b"bc");
        assert_eq!(retained.as_ref().as_ptr(), pointer);
    });
}
