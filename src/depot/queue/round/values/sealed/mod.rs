use std::cell::Cell;

use crate::depot::queue::{
    At, Linked, links,
    round::{Join, values::Values},
};

pub(super) mod slots;

type Address<'a, T, const G: usize, const N: usize> = At<'a, Values<T, G, N>, slots::Slot>;

fn saved<'a, T: Copy, const G: usize, const N: usize>(
    slot: &Address<'a, T, G, N>,
) -> &'a Cell<links::Index> {
    let (owner, index) = slot.parts();
    links::Index::resolve(unsafe { At::new(owner.block.values(), index) })
}

fn detach<'a, T: Copy, const G: usize, const N: usize>(
    slot: &Address<'a, T, G, N>,
    hook: &'a links::Hook,
    lane: links::Index,
) -> links::raw::Detached<'a> {
    let (owner, index) = slot.parts();
    let source = Join::values(unsafe { At::new(owner, lane) });
    Linked::<_, false, false>(source, index, hook).detach::<false>()
}
