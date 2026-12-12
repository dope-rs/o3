use std::pin::Pin;

use o3::base::cell::{brand, region};

struct Table<'id, P = ()> {
    token: region::Token<region::Identity<'id, 0, P>>,
    rows: [u32; 2],
}

#[derive(Clone, Copy)]
struct Seat<'id, P = ()> {
    row: usize,
    proof: region::Identity<'id, 0, P>,
}

impl<'id, P> Table<'id, P> {
    fn branded<N>(seed: region::Seed<'id, P, N>) -> Self {
        Self {
            token: seed.token(),
            rows: [0; 2],
        }
    }

    fn seat(&self, row: usize) -> Seat<'id, P> {
        Seat {
            row,
            proof: self.token.proof(),
        }
    }

    fn bump(&mut self, seat: Seat<'id, P>) -> u32 {
        let Seat { row, proof } = seat;
        let step = proof.bind(1_u32);
        self.rows[row] += *self.token.borrow(&step);
        self.rows[row]
    }
}

const _: () = {
    assert!(size_of::<region::Seed<'static>>() == 0);
    assert!(size_of::<region::Seed<'static, ((), ()), ((),)>>() == 0);
    assert!(size_of::<region::Token<region::Identity<'static>>>() == 0);
    assert!(size_of::<region::Token<region::Identity<'static, 0, ((), ())>>>() == 0);
    assert!(size_of::<region::Identity<'static>>() == 0);
    assert!(size_of::<region::Identity<'static, 0, ((), ((),))>>() == 0);
    assert!(size_of::<Seat<'static>>() == size_of::<usize>());
    assert!(size_of::<Seat<'static, ((), ())>>() == size_of::<usize>());
    assert!(size_of::<Table<'static>>() == size_of::<[u32; 2]>());
    assert!(size_of::<Table<'static, ((), ((),))>>() == size_of::<[u32; 2]>());
    assert!(!std::mem::needs_drop::<region::Seed<'static>>());
    assert!(!std::mem::needs_drop::<region::Seed<'static, ((), ()), ((),)>>());
};

#[test]
fn seed_brands_one_table() {
    let mut rows = [7_u32, 9];
    let total = region::Seed::scope(&mut rows, |seed, rows| {
        let mut table = Table::branded(seed);
        let seat = table.seat(1);
        let copy = seat;
        rows[0] += table.bump(seat);
        rows[0] + table.bump(copy)
    });
    assert_eq!((total, rows), (10, [8, 9]));
}

#[test]
fn nested_seeds_differ() {
    let total = region::Seed::scope(&mut (), |outer, ()| {
        let mut left = Table::branded(outer);
        region::Seed::scope(&mut (), |inner, ()| {
            let mut right = Table::branded(inner);
            let (first, second) = (left.seat(0), right.seat(1));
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
        let mut tables = (
            Table::branded(first),
            Table::branded(second),
            Table::branded(nested),
        );
        let (_, (mut io, _)) = brand::Identity::claim(seed);
        let seats = (tables.0.seat(0), tables.1.seat(1), tables.2.seat(0));
        let cell = io.bind(tables.0.bump(seats.0));
        *io.borrow_mut(&cell) += tables.1.bump(seats.1) + tables.1.bump(seats.1);
        *base += *io.borrow(&cell) + tables.2.bump(seats.2);
        *base
    });
    assert_eq!((total, base), (6, 6));
}
