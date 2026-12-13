use std::pin::Pin;

pub mod common;

use common::turn::Table;
use o3::base::cell::{brand, region};

#[test]
fn seed_brands_one_table() {
    let mut rows = [7_u32, 9];
    let total = region::Seed::scope(&mut rows, |seed, rows| {
        let (mut table, seat) = Table::branded(seed, 1);
        let copy = seat;
        rows[0] += table.bump(seat);
        rows[0] + table.bump(copy)
    });
    assert_eq!((total, rows), (10, [8, 9]));
}

#[test]
fn nested_seeds_differ() {
    let total = region::Seed::scope(&mut (), |outer, ()| {
        let (mut left, first) = Table::branded(outer, 0);
        region::Seed::scope(&mut (), |inner, ()| {
            let (mut right, second) = Table::branded(inner, 1);
            left.bump(first) + right.bump(second) + right.bump(second)
        })
    });
    assert_eq!(total, 4);
}

#[test]
fn seed_token_guards_cells() {
    let sum = region::Seed::scope(&mut 4_u64, |seed, base| {
        let mut token = seed.token();
        let cell = token.bind(*base);
        *token.borrow_mut(&cell) += 1;
        *base += *token.borrow(&cell);
        *base
    });
    assert_eq!(sum, 9);
}

#[test]
fn claim_splits_one_seed() {
    let mut state = 3_u32;
    let mut root = Pin::new(&mut state);
    region::Seed::scope(&mut root, |seed, root| {
        let (mut token, (mut io, mut state)) = brand::Identity::claim(seed);
        let pinned: Pin<&mut u32> = root.as_mut();
        let value = token.bind(*pinned);
        *token.pin_mut(Pin::new(&value)).get_mut() += 1;
        let (bytes, count) = (io.bind(1_u32), state.bind(2_u32));
        *io.borrow_mut(&bytes) += *token.borrow_pin(Pin::new(&value));
        *state.borrow_mut(&count) += *io.borrow(&bytes);
        *pinned.get_mut() = *state.borrow(&count);
    });
    assert_eq!(state, 7);
}

#[test]
fn split_peels_leaves() {
    let mut base = 1_u32;
    let total = region::Seed::scope(&mut base, |seed, base| {
        let (seed, first) = seed.split();
        let (seed, second) = seed.split();
        let (first, nested) = first.split();
        let (mut left, first) = Table::branded(first, 0);
        let (mut right, second) = Table::branded(second, 1);
        let (mut child, nested) = Table::branded(nested, 0);
        let (_, (mut io, _)) = brand::Identity::claim(seed);
        let cell = io.bind(left.bump(first));
        *io.borrow_mut(&cell) += right.bump(second) + right.bump(second);
        *base += *io.borrow(&cell) + child.bump(nested);
        *base
    });
    assert_eq!((total, base), (6, 6));
}
