use std::{cell::Cell, num, pin::Pin};

use o3::{
    base::cell::region,
    buffer::{self, storage::provided},
};

use crate::common::Counted;

#[derive(Debug)]
pub struct Item<'a>(pub [u8; 4], pub Counted<&'a Cell<Option<usize>>>);

impl AsMut<[u8]> for Item<'_> {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

pub struct Context;

impl buffer::raw::Fixed<Item<'_>> for Context {
    fn resident(&self) -> num::NonZero<u32> {
        num::NonZero::<u32>::MIN.saturating_add(3)
    }
    unsafe fn project<'a, 'id>(
        &'a self,
        item: &'a mut Item<'_>,
        limit: buffer::raw::Limit<'id>,
    ) -> buffer::raw::Projection<'a, 'id> {
        // SAFETY: this fixed item owns exactly the four bytes of the resident ceiling.
        unsafe { limit.project(&mut item.0) }
    }
}

pub trait Scoped<T, C, L: provided::raw::Layout> {
    fn scope<S, R>(
        &mut self,
        state: Pin<&mut S>,
        run: impl for<'d> FnOnce(
            region::Seed<'d>,
            provided::raw::Root<'d, T, C, L>,
            Pin<&'d mut S>,
        ) -> R,
    ) -> R;
}

impl<T, C> Scoped<T, C, Cell<u32>> for provided::raw::Arena<T, C> {
    fn scope<S, R>(
        &mut self,
        state: Pin<&mut S>,
        run: impl for<'d> FnOnce(region::Seed<'d>, provided::raw::Root<'d, T, C>, Pin<&'d mut S>) -> R,
    ) -> R {
        let mut input = (self, state);
        region::Seed::scope(&mut input, |seed, (arena, state)| {
            let (root, terminal) = unsafe { arena.enter_scope() };
            let result = run(seed, root, state.as_mut());
            terminal.for_each(drop);
            result
        })
    }
}

impl<T, C: buffer::raw::Fixed<T>> Scoped<T, C, ()> for provided::raw::Arena<T, C, ()> {
    fn scope<S, R>(
        &mut self,
        state: Pin<&mut S>,
        run: impl for<'d> FnOnce(
            region::Seed<'d>,
            provided::raw::Root<'d, T, C, ()>,
            Pin<&'d mut S>,
        ) -> R,
    ) -> R {
        let accounts = self.capacity().get();
        let mut input = (self, state);
        let result = region::Seed::scope(&mut input, |seed, (arena, state)| {
            let root = unsafe { arena.enter(accounts) };
            run(seed, root, state.as_mut())
        });
        unsafe { input.0.refund_ended() };
        result
    }
}
