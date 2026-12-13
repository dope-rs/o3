pub mod common;

use std::{cell::Cell, mem::MaybeUninit, ops::ControlFlow, ptr};

use common::Order;
use o3::mem::slot::{Step, Vacant};

#[test]
fn batch_output() {
    let drops = Cell::new(Some(0));
    let mut place = MaybeUninit::uninit();
    let address = place.as_ptr();
    let owner = Vacant::new(&mut place).insert(Order(&drops, 1));
    let owner = Step::run::<()>(owner, |mut step| {
        let value = step.get_mut();
        assert!(ptr::eq(value, address));
        value.1 = 2;
        ControlFlow::Continue(step.resume())
    })
    .continue_value()
    .expect("writer");
    let finished = Step::run(owner, |step| {
        let (value, _) = step.take();
        assert!(ptr::eq(&*value, address));
        ControlFlow::Break(value.into_inner())
    });
    assert_eq!(drops.get(), Some(0));
    drop(finished.break_value().expect("finished"));
    assert_eq!(drops.get(), Some(2));
    let owner = Vacant::new(&mut place).insert(Order(&drops, 3));
    assert!(Step::run(owner, |_| ControlFlow::Break(())).is_break());
    assert_eq!(drops.get(), Some(23));
}
