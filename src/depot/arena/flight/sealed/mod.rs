use std::{marker::PhantomData, ptr::NonNull};

use builder::Slots;
use entry::{Entry, Live, Vacant};
use handles::Port;
use store::{Allocation, Drain, Group};
use wire::Wire;

pub(super) mod backing;
pub(super) mod builder;
pub(super) mod entry;
pub(super) mod handles;
pub(super) mod store;
pub(super) mod wire;

type Brand<'d, P, T> = PhantomData<*mut (&'d (), P, T)>;
type Directory<T, const I: u32, const G: u32> = Vec<NonNull<Entry<T, I, G>>>;

const LEASED: u64 = 1 << 63;
const ATTACHED: usize = 1;
const PENDING: usize = 2;
const BOUND: usize = 4;
const FLAGS: usize = ATTACHED | PENDING | BOUND;
const RETIRED: usize = ATTACHED | BOUND;
const RESERVED: usize = ATTACHED | PENDING;

enum Preparation<'d, P, T: Copy, const I: u32, const G: u32> {
    Reuse(Slots<'d, P, T, I, G>),
    New(Allocation<T, I, G>),
}
