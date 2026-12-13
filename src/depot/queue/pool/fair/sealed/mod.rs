use std::cell;

pub(super) mod bindings;
pub(super) mod members;

fn try_charge<E>(held: u32, shared: &cell::Cell<u32>, full: E) -> Result<(), E> {
    if held != 0 {
        shared.set(shared.get().checked_sub(1).ok_or(full)?);
    }
    Ok(())
}

fn refund(left: u32, shared: &cell::Cell<u32>) {
    if left != 0 {
        shared.set(shared.get() + 1);
    }
}
