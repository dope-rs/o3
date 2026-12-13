use std::cell;

use crate::depot::{self, queue::links};

/// # Safety
/// Any predecessor belongs to this chain in the retained store.
pub(super) unsafe fn next<'a, const PLANE: usize, H: depot::raw::Hooks<PLANE> + ?Sized>(
    head: &'a cell::Cell<u32>,
    hooks: &'a H,
    before: Option<links::Index>,
) -> &'a cell::Cell<u32> {
    match before {
        Some(index) => &unsafe { hooks.hook_raw(index) }.next,
        None => head,
    }
}

/// The detached hook belongs to this store and the retained edge is this chain's tail or empty head.
pub(super) fn attach(
    tail: &cell::Cell<u32>,
    vacant: links::raw::Detached<'_>,
    (last, edge): (u32, &cell::Cell<u32>),
) {
    let (hook, index) = vacant.into_parts();
    edge.set(index.raw());
    hook.previous.set(last);
    hook.next.set(links::Index::END);
    tail.set(index.raw());
}

/// # Safety
/// The linked hook is at `index`, `after` is its successor, and `front` may be true only at the head.
pub(super) unsafe fn bypass<
    'a,
    C: Copy,
    const PLANE: usize,
    H: depot::raw::Hooks<PLANE> + ?Sized,
>(
    chain: &links::raw::Chain<C>,
    hooks: &H,
    index: links::Index,
    hook: &'a links::Hook,
    front: bool,
    after: Option<links::Index>,
) -> links::raw::Detached<'a> {
    let before = if front { None } else { hook.prev_index() };
    let left = unsafe { next::<PLANE, _>(&chain.head, hooks, before) };
    let right = match after {
        Some(index) => &unsafe { hooks.hook_raw(index) }.previous,
        None => &chain.tail,
    };
    left.set(links::Index::encode(after));
    right.set(links::Index::encode(before));
    unsafe { links::raw::Detached::new(hook, index) }
}
