use std::{
    marker::PhantomData,
    mem::{ManuallyDrop, MaybeUninit},
    ops::ControlFlow,
    ptr::NonNull,
};

use crate::{
    alloc::{self, array},
    depot::arena::{
        flight::sealed::{
            Brand, Directory, Drain, Group, LEASED, Preparation, Vacant, Wire, backing::Backing,
            handles::Ticket, store::Store,
        },
        slab,
    },
    mem::slot,
};

pub struct Builder<'d, P, T: Copy, const I: u32, const G: u32> {
    pub(super) arena: &'d Store<T, I, G>,
    pub(super) owner: Brand<'d, P, T>,
}

#[must_use]
pub struct Prepared<'s, 'd, P, T: Copy, const I: u32, const G: u32, const N: usize, B: 'd> {
    arena: &'d Store<T, I, G>,
    states: [Preparation<'d, P, T, I, G>; N],
    directory: Option<Directory<T, I, G>>,
    loan: PhantomData<&'s mut B>,
}

pub struct Slots<'d, P, T: Copy, const I: u32, const G: u32, B = ()> {
    pub(super) group: NonNull<Group<T, I, G>>,
    pub(super) owner: Brand<'d, (P, B), T>,
}

impl<'d, P, T: Copy, const I: u32, const G: u32> Builder<'d, P, T, I, G> {
    pub fn drain(&self) -> Drain<'d, P, T, I, G> {
        Drain {
            arena: self.arena,
            owner: PhantomData,
        }
    }

    pub fn try_batch<const N: usize, B: 'd>(
        &mut self,
        caps: [usize; N],
    ) -> Result<Prepared<'_, 'd, P, T, I, G, N, B>, alloc::Error> {
        const { assert!(N > 0) };
        if !Wire::<T, I, G>::VALID {
            return Err(alloc::Error::Overflow);
        }
        let arena = self.arena;
        let mut end = arena.len();
        let mut rest = caps.iter().try_fold(0usize, |sum, &n| sum.checked_add(n));
        let mut entries = MaybeUninit::uninit();
        let mut fill = array::raw::Fill::new(slot::Vacant::<[_; N]>::new(&mut entries));
        let states = loop {
            let vacant = match fill.next() {
                ControlFlow::Continue(vacant) => vacant,
                ControlFlow::Break(full) => break full.into_inner(),
            };
            let capacity = *vacant.get(&caps);
            rest = rest.map(|left| left - capacity);
            let state = if vacant.index() + 1 == N {
                arena.prepare::<P, B>(&mut end, capacity, rest)?
            } else {
                arena.prepare::<P, ()>(&mut end, capacity, rest)?
            };
            fill = vacant.insert(state);
        };
        Ok(Prepared {
            arena,
            states,
            directory: arena.try_plan(end)?,
            loan: PhantomData,
        })
    }
}

impl<'d, P, T: Copy, const I: u32, const G: u32, const N: usize>
    Prepared<'_, 'd, P, T, I, G, N, ()>
{
    pub fn groups(self) -> [Slots<'d, P, T, I, G>; N] {
        self.arena.commit(self.states, self.directory, self.loan)
    }
}

impl<'d, P, T: Copy, const I: u32, const G: u32, B: 'd> Prepared<'_, 'd, P, T, I, G, 2, B> {
    pub fn split(self) -> (Slots<'d, P, T, I, G>, Backing<'d, P, T, I, G, B>) {
        let [plain, typed] = self.arena.commit(self.states, self.directory, self.loan);
        (plain, Backing::new(typed.output()))
    }

    pub fn outputs(self) -> (Slots<'d, P, T, I, G>, Slots<'d, P, T, I, G, B>)
    where
        B: Copy,
    {
        let [plain, typed] = self.arena.commit(self.states, self.directory, self.loan);
        (plain, typed.output())
    }
}

impl<'d, P, T: Copy, const I: u32, const G: u32, B: Copy + 'd> Prepared<'_, 'd, P, T, I, G, 1, B> {
    pub fn output(self) -> Slots<'d, P, T, I, G, B> {
        let [typed] = self.arena.commit(self.states, self.directory, self.loan);
        typed.output()
    }
}

impl<'d, P, T: Copy, const I: u32, const G: u32> Slots<'d, P, T, I, G> {
    fn output<B: 'd>(self) -> Slots<'d, P, T, I, G, B> {
        Slots {
            group: ManuallyDrop::new(self).group,
            owner: PhantomData,
        }
    }
}

impl<'d, P, T: Copy, const I: u32, const G: u32, B: 'd> Slots<'d, P, T, I, G, B> {
    pub fn try_vacancy(&self) -> Result<Vacant<'_, 'd, P, T, I, G, B>, slab::Vacancy> {
        unsafe { Vacant::new(self.group) }
    }

    pub fn take(
        &mut self,
        ticket: Ticket<'d, P, T, I, G, B>,
    ) -> Result<&B, Ticket<'d, P, T, I, G, B>>
    where
        B: Copy,
    {
        let entry = ticket.settle(self.group)?;
        Ok(unsafe { &*Backing::<P, T, I, G, B>::pointer(entry) })
    }
}

impl<P, T: Copy, const I: u32, const G: u32, B> Drop for Slots<'_, P, T, I, G, B> {
    fn drop(&mut self) {
        let state = &unsafe { self.group.as_ref() }.admission;
        state.set(state.get() & !LEASED);
    }
}

const _: () = {
    assert!(size_of::<Store<u64, 24, 32>>() == 4 * size_of::<usize>());
    assert!(align_of::<Store<u64, 24, 32>>() == align_of::<usize>());
    assert!(size_of::<Slots<'static, (), u64, 24, 32>>() == size_of::<usize>());
};
