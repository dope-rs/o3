mod receipt;
mod seed;
mod turn;

use std::{
    pin::{Pin, pin},
    ptr,
};

use crate::common::erase::Work;
use o3::base::cell::{self, brand, region};

#[test]
fn borrows_branded_regions() {
    let mut root = pin!(());
    region::Seed::scope(&mut root, |seed, _| {
        let (mut token, (mut io, mut state)) = brand::Identity::claim(seed);
        let value = token.bind(1);
        *token.pin_mut(Pin::new(&value)).get_mut() = 2;
        assert_eq!(*token.borrow_pin(Pin::new(&value)), 2);
        let buffer = io.bind(1_u64);
        let mut counter = state.proof().bind(2_u64);
        let count = state.borrow_mut(&counter);
        let bytes = io.borrow_mut(&buffer);
        *bytes += *count;
        *count += *bytes;
        assert_eq!((*io.borrow(&buffer), *state.borrow(&counter)), (3, 5));
        *io.borrow_mut(&buffer) += 2;
        *state.borrow_mut(&counter) += 3;
        assert_eq!(*state.borrow(&counter), 8);
        *state.borrow_mut(&counter) += 1;
        assert_eq!(buffer.into_inner(), 5);
        assert_eq!(*counter.get_mut(), 9);
    });
}

#[test]
fn bound_entries() {
    let owners = [Work(17), Work(23)];
    let [a, b] = owners
        .each_ref()
        .map(|work| cell::raw::Bound::new(work).context());
    assert_eq!(
        [a, b],
        owners
            .each_ref()
            .map(|work| ptr::from_ref(work).cast_mut().cast())
    );
    let none = ptr::null();
    let calls = [
        (a, 42, [c"a".as_ptr(), none, c"main".as_ptr(), none]),
        (b, 43, [none, c"b".as_ptr(), none, c"origin".as_ptr()]),
    ];
    // SAFETY: Both Work values stay live and shared. Names are C literals or null.
    unsafe {
        assert_eq!(cell::raw::Bound::<Work>::progress(a), owners[0].0);
        assert_eq!(cell::raw::Bound::<Work>::progress(b), owners[1].0);
        for (owner, (ctx, action, [first, second, db, origin])) in owners.iter().zip(calls) {
            assert_eq!(
                cell::raw::Bound::<Work>::authorizer(ctx, action, first, second, db, origin),
                -owner.0
            );
        }
    }
}
