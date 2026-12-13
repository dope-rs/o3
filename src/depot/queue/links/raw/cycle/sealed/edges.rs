use crate::depot::{
    self,
    queue::{Ring, links},
};

pub(super) fn append(
    (tail, last): (links::Index, &links::Hook),
    (index, hook): (links::Index, &links::Hook),
    (head, first): (links::Index, &links::Hook),
) {
    hook.previous.set(tail.raw());
    hook.next.set(head.raw());
    last.next.set(index.raw());
    first.previous.set(index.raw());
}

pub(super) fn move_to_back<const FRONT: bool>(
    Ring(_, hooks, index): Ring<'_, impl depot::raw::Hooks + ?Sized, FRONT>,
    head: links::Index,
) {
    // SAFETY: a head distinct from this member has a live predecessor.
    let first = unsafe { hooks.hook_raw(head) };
    let tail = unsafe { links::Index::new_raw(first.previous.get()) };
    if tail == index {
        return;
    }
    // SAFETY: an interior member and both its neighbors are live in the same store.
    let hook = unsafe { hooks.hook_raw(index) };
    let prev = unsafe { links::Index::new_raw(hook.previous.get()) };
    let next = unsafe { links::Index::new_raw(hook.next.get()) };
    let before = unsafe { hooks.hook_raw(prev) };
    let after = unsafe { hooks.hook_raw(next) };
    let last = unsafe { hooks.hook_raw(tail) };
    before.next.set(next.raw());
    after.previous.set(prev.raw());
    append((tail, last), (index, hook), (head, first));
}
