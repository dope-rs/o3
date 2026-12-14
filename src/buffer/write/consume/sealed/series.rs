use std::{iter, mem::MaybeUninit, num::NonZero, ptr::NonNull};

use crate::{
    buffer::{
        self, View,
        bytes::bounded,
        hold::{self, limits},
        resident,
        storage::{self, Shared, range::Empty as _, sealed},
        write::consume::scope::Prefix,
    },
    mem::{Rejected, slot},
};

pub struct Replay<'a, S> {
    view: View<'a, S>,
    start: u32,
    first: u32,
}

impl<'a, S: buffer::raw::Source> Replay<'a, S> {
    pub fn extend_be32<const MAX: u32>(
        input: &'a mut buffer::raw::Input<&mut S, Prefix<MAX>>,
        tag: u8,
        limit: u32,
    ) -> (Self, NonZero<u32>) {
        let (view, first, count) = buffer::raw::extend_be32(input, tag, limit);
        let replay = Self {
            view,
            start: first.start,
            first: first.end.get() - first.start,
        };
        (replay, count)
    }

    pub fn single<const MAX: u32>(input: &'a buffer::raw::Input<&mut S, Prefix<MAX>>) -> Self {
        let view = input.view();
        Self {
            view,
            start: 0,
            first: view.len() as u32,
        }
    }

    pub const fn view(&self) -> View<'a, S> {
        self.view
    }

    fn bind<'d>(&self, bytes: Shared<hold::Owner<'d>>) -> Stored<'d> {
        let body = unsafe { bytes.as_ref().get_unchecked(self.start as usize..) };
        Stored {
            ptr: NonNull::from(body).cast(),
            len: body.len() as u32,
            first: self.first,
            owner: bytes.into_owner(),
        }
    }

    pub fn try_retain<'d>(
        &self,
        budget: resident::Budget<'d, S::Payer>,
    ) -> Result<Stored<'d>, hold::Error>
    where
        S: hold::raw::Retain<'d>,
    {
        let mut place = MaybeUninit::<Shared<hold::Owner<'d>>>::uninit();
        let bytes = S::try_retain(self.view, budget, slot::Vacant::new(&mut place))?;
        Ok(self.bind(bytes.into_inner()))
    }

    pub fn try_copy<'d>(
        &self,
        budget: resident::Budget<'d, S::Payer>,
    ) -> Result<Stored<'d>, hold::Error>
    where
        S: hold::raw::Retain<'d>,
    {
        let mut place = MaybeUninit::<Shared<hold::Owner<'d>>>::uninit();
        let bytes = S::try_copy(self.view, budget, slot::Vacant::new(&mut place))?;
        Ok(self.bind(bytes.into_inner()))
    }

    pub fn try_share<'d>(
        &self,
        budget: resident::Budget<'d, S::Payer>,
        headroom: limits::Bound,
    ) -> Result<Option<Stored<'d>>, hold::Error>
    where
        S: hold::raw::Retain<'d>,
    {
        let mut place = MaybeUninit::<Shared<hold::Owner<'d>>>::uninit();
        let result = S::try_share(self.view, budget, headroom, slot::Vacant::new(&mut place))
            .map_err(Rejected::discard)?;
        Ok(result
            .continue_value()
            .map(|bytes| self.bind(bytes.into_inner())))
    }
}

pub struct Stored<'d> {
    owner: hold::Owner<'d>,
    ptr: NonNull<u8>,
    len: u32,
    first: u32,
}

const _: () = assert!(size_of::<Stored<'_>>() == size_of::<Shared<hold::Owner<'_>>>());

impl AsRef<[u8]> for Stored<'_> {
    fn as_ref(&self) -> &[u8] {
        unsafe { sealed::range(self.ptr.as_ptr(), 0, self.len as usize) }
    }
}

impl<'d> Stored<'d> {
    pub const EMPTY: Self = Self {
        owner: hold::Owner(hold::Backing::Shared(resident::State::EMPTY)),
        ptr: NonNull::dangling(),
        len: 0,
        first: 0,
    };

    pub fn into_shared(self) -> Shared<hold::Owner<'d>> {
        unsafe { storage::raw::Extent::from_bytes(self.as_ref()).bind(self.owner) }
    }

    pub fn slices(
        &self,
    ) -> impl Iterator<Item = bounded::raw::Input<&[u8], { u32::MAX as usize }>> {
        // SAFETY: the first body fits its retained group. Each nonempty
        // suffix starts with a complete frame admitted by extend_be32.
        let (first, mut tail) = unsafe { self.as_ref().split_at_unchecked(self.first as usize) };
        iter::once(unsafe { bounded::raw::Input::new(first) }).chain(iter::from_fn(move || {
            if tail.is_empty() {
                return None;
            }
            unsafe {
                let size = tail.as_ptr().add(1).cast::<u32>().read_unaligned();
                let (body, rest) = tail
                    .get_unchecked(5..)
                    .split_at_unchecked((u32::from_be(size) - 4) as usize);
                tail = rest;
                Some(bounded::raw::Input::new(body))
            }
        }))
    }
}
