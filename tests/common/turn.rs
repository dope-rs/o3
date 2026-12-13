use std::cell::Cell;

use o3::base::cell::{
    region,
    turn::{Access, Family, Step},
};

type Seat<'id, P> = (usize, region::Identity<'id, 0, P>);

pub struct Table<'id, P> {
    token: region::Token<region::Identity<'id, 0, P>>,
    rows: [u32; 2],
}

impl<'id, P> Table<'id, P> {
    pub fn branded<N>(seed: region::Seed<'id, P, N>, row: usize) -> (Self, Seat<'id, P>) {
        const {
            assert!(size_of::<region::Seed<'id, P, N>>() == 0);
            assert!(!std::mem::needs_drop::<region::Seed<'id, P, N>>());
            assert!(size_of::<region::Identity<'id, 0, P>>() == 0);
            assert!(size_of::<region::Token<region::Identity<'id, 0, P>>>() == 0);
            assert!(size_of::<Seat<'id, P>>() == size_of::<usize>());
            assert!(size_of::<Self>() == size_of::<[u32; 2]>());
        }
        let token = seed.token();
        let seat = (row, token.proof());
        (
            Self {
                token,
                rows: [0; 2],
            },
            seat,
        )
    }

    pub fn bump(&mut self, (row, proof): Seat<'id, P>) -> u32 {
        let value = &mut self.rows[row];
        *value += *self.token.borrow(&proof.bind(1_u32));
        *value
    }
}

pub enum Input {}

impl Family for Input {
    type Input<'turn> = &'turn mut usize;
}

pub struct Tick;

impl Step<Input> for Tick {
    type Output = bool;

    fn run<'s, 'turn: 's>(self, input: &'s mut &'turn mut usize, first: bool) -> bool {
        **input += 1;
        first
    }
}

pub struct Watch<'a, 'id>(pub Access<'id, Input>, pub &'a Cell<bool>);

impl Drop for Watch<'_, '_> {
    fn drop(&mut self) {
        self.1.set(self.0.step(Tick).is_none());
    }
}

pub struct Transfer;

impl Family for Transfer {
    type Input<'turn> = (&'turn u8, Cell<&'turn u8>);
}

impl Step<Transfer> for Transfer {
    type Output = ();

    fn run<'s, 'turn: 's>(self, input: &'s mut <Self as Family>::Input<'turn>, _: bool) {
        input.1.set(input.0);
    }
}
