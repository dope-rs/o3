use std::{mem, ptr};

use crate::alloc::{self, array, tail::Plan};
use crate::base::num;

mod block;
mod portion;
mod resident;
mod uninit;
mod view;

pub use block::Block;
use block::Sealed;
pub use portion::Portion;
pub use resident::Resident;
pub use uninit::Uninit;
pub use view::View;

#[repr(C)]
pub(in crate::alloc) struct Prefix<H, T, N: alloc::raw::TailExtent> {
    header: H,
    plan: Plan<H, T, N>,
}

pub struct Headed<H, T, N: alloc::raw::TailExtent = usize> {
    block: Block<H, mem::MaybeUninit<T>, N>,
    extent: N,
}

impl<H, T, N: alloc::raw::TailExtent> array::raw::Site for Headed<H, T, N> {
    type Item = T;
    type Place = ptr::NonNull<T>;
    type Full = Block<H, T, N>;

    fn extent(&self) -> usize {
        self.extent.len()
    }

    fn place(&mut self) -> ptr::NonNull<T> {
        View::new(&self.block).data().cast()
    }

    fn settle(self, _: array::raw::Filled<Self>) -> Block<H, T, N> {
        Sealed(self.block).finish()
    }
}

impl<H, T, N: alloc::raw::TailExtent, P> array::raw::Fill<Headed<H, T, N>, P> {
    pub fn header(&self) -> &H {
        View::new(&self.site().block).header()
    }
}

impl<H, T, N: alloc::raw::TailExtent> array::raw::Fill<Headed<H, T, N>, array::raw::Vacant> {
    pub fn ordinal(&self) -> N::Index {
        num::raw::Width::from_usize(self.index())
    }
}

const _: () = {
    type Plain = array::raw::Fill<Headed<usize, usize>>;
    assert!(mem::size_of::<Plain>() == 3 * mem::size_of::<usize>());
};
