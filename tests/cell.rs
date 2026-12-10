use std::pin::Pin;

use o3::base::cell::{brand, local};

#[test]
fn borrows_branded_regions() {
    brand::Identity::scope_pinned(Pin::new(&mut ()), |mut token, (mut io, mut state), _| {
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
        *local::Access::new(&mut io).into_inner().borrow_mut(&buffer) += 2;
        *local::Access::new(&mut state)
            .into_inner()
            .borrow_mut(&counter) += 3;
        assert_eq!(*state.borrow(&counter), 8);
        *local::Access::new(&mut state)
            .into_inner()
            .borrow_mut(&counter) += 1;
        assert_eq!(buffer.into_inner(), 5);
        assert_eq!(*counter.get_mut(), 9);
    });
}
