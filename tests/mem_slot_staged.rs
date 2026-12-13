pub mod common;

use std::{cell::Cell, hint, ptr};

use common::{
    Order,
    alloc::owner::{CALLS, ZstOrder},
};
use o3::{base::Either, mem::slot};

type Pair<'a> = ((Order<'a>,), (ZstOrder,));

#[test]
fn stages_fields() {
    for (stop, expected) in [(0usize, 0), (1, 3), (2, 3), (3, 32), (4, 32), (5, 32)] {
        let order = Cell::new(Some(0));
        CALLS.set(0);
        let mut fields = slot::raw::Prefix::<(Pair<'_>, Pair<'_>)>::default();
        for index in 0..stop.min(4) {
            assert!(matches!(fields.stage(), slot::raw::Stage::Next(_)));
            let slot::raw::Stage::Next(place) = fields.stage() else {
                panic!("vacancy");
            };
            let (pair, digit) = match place.select() {
                Either::Left(pair) => (pair, 1),
                Either::Right(pair) => (pair, 2),
            };
            match pair.select() {
                Either::Left(item) => item.insert(Order(&order, digit)),
                Either::Right(pad) => pad.insert(ZstOrder),
            }
            if index == 0 {
                fields = hint::black_box(fields);
            }
        }
        let (left, right) = fields.fields().split();
        let (first, zst) = left.split();
        let (last, end) = right.split();
        assert_eq!(zst.get_mut().is_some(), stop >= 2);
        assert_eq!(last.get_mut().is_some(), stop >= 3);
        assert_eq!(end.get_mut().is_some(), stop >= 4);
        let field = first.get_mut();
        assert_eq!(field.is_some(), stop >= 1);
        if let Some(value) = field {
            value.1 = 3;
            let address = ptr::from_mut(value);
            let first = fields.fields().split().0.split().0;
            assert_eq!(first.get_mut().map(ptr::from_mut), Some(address));
        }
        if stop == 5 {
            let slot::raw::Stage::Done(full) = fields.stage() else {
                panic!("complete");
            };
            let result = full.take();
            assert!(matches!(fields.stage(), slot::raw::Stage::Released));
            assert!(fields.fields().split().0.split().0.get_mut().is_none());
            assert_eq!(order.get(), Some(0));
            drop(result);
        } else if stop == 3 {
            fields = slot::raw::Prefix::RELEASED;
            assert!(matches!(fields.stage(), slot::raw::Stage::Released));
        }
        drop(fields);
        assert_eq!(CALLS.get(), stop.min(4) / 2);
        assert_eq!(order.get(), Some(expected));
    }
}
