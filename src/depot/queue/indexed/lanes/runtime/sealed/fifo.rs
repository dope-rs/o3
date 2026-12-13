use std::{marker::PhantomData, mem, num::NonZero, ops::ControlFlow};

use crate::{
    alloc::{self, plane},
    depot::{
        self, Bounds, capacity,
        index::Initialized,
        queue::{
            At,
            indexed::{lanes, planes::groups},
            links, tagged,
        },
    },
};

type Shape<T, H> = alloc::raw::Columns<lanes::Value<T>, H, (), (), u32, u32>;
type Block<T, C, L, H> = alloc::raw::Block<Shape<T, H>, PhantomData<(C, L)>, (), lanes::Value<T>>;

/// Exclusive indexed storage whose lane count and endpoint layout are fixed at construction.
#[repr(transparent)]
pub struct Fifo<
    T,
    C: depot::raw::Count = capacity::Count,
    L: depot::raw::Count = capacity::Count,
    H: tagged::raw::Head = links::raw::Chain,
> {
    block: Block<T, C, L, H>,
}

impl<T, C: depot::raw::Count, L: depot::raw::Count, H: tagged::raw::Head> Unpin
    for Fifo<T, C, L, H>
{
}

impl<T, C: depot::raw::Count, L: depot::raw::Count, H: tagged::raw::Head> Fifo<T, C, L, H> {
    pub fn try_new(shape: tagged::Domain<[H], C, L>) -> Result<Self, alloc::Error> {
        const { assert!(mem::align_of::<lanes::Value<T>>() >= mem::align_of::<H>()) };
        let extent = Shape::try_split(shape.capacity().count().raw(), shape.lanes().count().raw())?;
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
                        block: memory.finish(PhantomData),
                    });
                }
            };
        }
    }

    pub fn endpoint(&self, hash: u64) -> NonZero<u32> {
        const { assert!(L::MIN != 0) };
        let lanes = alloc::raw::Shape::tail_len(self.block.extent()) as u32;
        let lane = hash as u32 & (lanes - 1);
        // SAFETY: a lane index is below the nonzero u32 count, hence below u32::MAX.
        unsafe { links::Index::new_raw(lane) }.endpoint()
    }

    pub fn nodes(&self) -> &[lanes::Value<T>] {
        self.block.as_ref()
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
        (word as usize) < alloc::raw::Shape::len(self.block.extent())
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

    fn project(
        live: depot::raw::Proof<(Self, links::Index), Initialized<links::raw::Chain>>,
    ) -> Self::Output {
        let (fifo, index) = live.into_inner();
        unsafe { (*fifo.nodes().get_unchecked(index.get()).value.get()).assume_init_ref() }
    }
}

struct Records<'a, T, const N: usize> {
    nodes: &'a [lanes::Value<T>],
    endpoint: NonZero<u32>,
    next: Option<links::Index>,
}

impl<T: Copy, C: depot::raw::Count, const N: usize, const M: usize>
    Fifo<T, groups::Rows<C, N>, groups::Buckets<C, M>, links::raw::List>
{
    pub fn try_replace(
        &mut self,
        row: links::Index,
        values: [Option<(u64, &T)>; N],
    ) -> Result<(), Bounds<links::Index>> {
        let (groups, _) = self.nodes().as_chunks::<N>();
        let Some(group) = groups.get(row.get()) else {
            return Err(Bounds {
                index: row,
                capacity: groups.len(),
            });
        };
        let start = row.raw() * N as u32;
        let indices = links::Index::positions(start..start + N as u32);
        for ((node, value), index) in group.iter().zip(values).zip(indices) {
            let detached = if node.hook.is_linked(index) {
                Some(unsafe { node.hook.detach(self, index) })
            } else {
                None
            };
            if let Some((hash, value)) = value {
                let endpoint = self.endpoint(hash);
                unsafe {
                    (*node.value.get()).write(*value);
                    node.hook.push::<true, _>(self, endpoint, index);
                }
            } else if let Some(hook) = detached {
                hook.idle();
            }
        }
        Ok(())
    }

    pub fn bucket(&self, hash: u64) -> impl Iterator<Item = (links::Index, &T)> {
        let endpoint = self.endpoint(hash);
        let lane = links::Index::from_tag(endpoint);
        let heads = depot::raw::TagStore::heads(self);
        let head = links::Index::resolve(unsafe { At::new(heads, lane) });
        Records::<_, N> {
            nodes: self.nodes(),
            endpoint,
            next: head.first(),
        }
    }
}

impl<'a, T, const N: usize> Iterator for Records<'a, T, N> {
    type Item = (links::Index, &'a T);

    fn next(&mut self) -> Option<Self::Item> {
        let index = self.next?;
        let node = unsafe { self.nodes.get_unchecked(index.get()) };
        self.next = unsafe { node.hook.next_in(self.endpoint) };
        let row = unsafe { links::Index::new_raw(index.raw() / N as u32) };
        Some((row, unsafe { (*node.value.get()).assume_init_ref() }))
    }
}

const _: () = assert!(mem::size_of::<Fifo<()>>() == 3 * mem::size_of::<usize>());
