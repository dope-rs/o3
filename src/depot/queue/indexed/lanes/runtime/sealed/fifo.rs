use std::{mem, num::NonZero, ops::ControlFlow};

use runtime::sealed::capacity::Capacity;

use crate::{
    alloc::{self, plane},
    depot::{
        self, capacity,
        queue::{
            indexed::lanes::{self, runtime},
            links, tagged,
        },
    },
};

/// Exclusive indexed storage whose lane count and endpoint layout are fixed at construction.
#[repr(transparent)]
pub struct Fifo<
    T,
    C: depot::raw::Count = capacity::Count,
    L: depot::raw::Count = capacity::Count,
    H: tagged::raw::Head = links::raw::Chain,
> {
    block: alloc::raw::Block<Capacity<T, C, L, H>, (), (), lanes::Value<T>>,
}

impl<T, C: depot::raw::Count, L: depot::raw::Count, H: tagged::raw::Head> Unpin
    for Fifo<T, C, L, H>
{
}

impl<T, C: depot::raw::Count, L: depot::raw::Count, H: tagged::raw::Head> Fifo<T, C, L, H> {
    pub fn try_new(shape: tagged::Domain<[H], C, L>) -> Result<Self, alloc::Error> {
        let extent = Capacity::try_new(shape)?;
        let mut fill = alloc::raw::Uninit::try_new(extent)?.fill::<plane::Root>();
        let memory = loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => {
                    let index = unsafe { links::Index::new_usize(vacant.index()) };
                    vacant.insert(lanes::Value::vacant(index))
                }
                ControlFlow::Break(memory) => break memory,
            };
        };
        let mut fill = memory.fill::<plane::Tail>();
        loop {
            fill = match fill.next() {
                ControlFlow::Continue(vacant) => vacant.insert(H::default()),
                ControlFlow::Break(memory) => {
                    return Ok(Self {
                        block: memory.finish(()),
                    });
                }
            };
        }
    }

    pub fn endpoint(&self, hash: u64) -> NonZero<u32> {
        const { assert!(L::MIN != 0) };
        let lane = hash as u32 & (self.lanes().count().raw() - 1);
        // SAFETY: a lane index is below the nonzero u32 count, hence below u32::MAX.
        unsafe { links::Index::new_raw(lane) }.endpoint()
    }

    pub fn nodes(&self) -> &[lanes::Value<T>] {
        self.block.as_ref()
    }

    pub(in crate::depot::queue::indexed::lanes::runtime) const fn lanes(&self) -> L {
        self.block.extent().shape().lanes()
    }
}

impl<T, C: depot::raw::Count, L: depot::raw::Count, H: tagged::raw::Head> Drop
    for Fifo<T, C, L, H>
{
    fn drop(&mut self) {
        if !mem::needs_drop::<T>() {
            return;
        }
        let heads = self.block.tail();
        for (lane, head) in links::Index::positions(0..heads.len() as u32).zip(heads) {
            let endpoint = lane.endpoint();
            while let Some(index) = head.first() {
                // SAFETY: this original head retains the initialized payload until its unlink.
                let node = unsafe { self.nodes().get_unchecked(index.get()) };
                unsafe {
                    node.hook.unlink_head(self, endpoint, head, index);
                    (*node.value.get()).assume_init_drop();
                }
            }
        }
    }
}

// SAFETY: construction retains the allocation's validated immutable shape and initializes every hook.
unsafe impl<T, C: depot::raw::Count, L: depot::raw::Count, H: tagged::raw::Head>
    depot::raw::TagStore for Fifo<T, C, L, H>
{
    type Head = H;
    type Heads = [H];
    fn heads(&self) -> &Self::Heads {
        self.block.tail()
    }
    fn is_node(&self, word: u32) -> bool {
        (word as usize) < self.block.extent().shape().capacity().count().get()
    }
    unsafe fn hook(&self, index: links::Index) -> &tagged::raw::Hook {
        &unsafe { self.nodes().get_unchecked(index.get()) }.hook
    }
}

// SAFETY: the initialized lane proof retains this exact owner's live payload.
unsafe impl<'a, T, C: depot::raw::Count, L: depot::raw::Count, H: tagged::raw::Head>
    depot::raw::Project<links::Index, links::raw::Chain> for &'a Fifo<T, C, L, H>
{
    type Output = &'a T;

    unsafe fn project(self, index: links::Index) -> Self::Output {
        unsafe { (*self.nodes().get_unchecked(index.get()).value.get()).assume_init_ref() }
    }
}

const _: () = assert!(mem::size_of::<Fifo<()>>() == 3 * mem::size_of::<usize>());
