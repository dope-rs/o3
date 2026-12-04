use crate::{
    buffer::segments::{self, assembly, ranges},
    depot::{
        arena::linked::{self, fifo::ends},
        capacity,
    },
    mem,
};
use std::{convert::Infallible, num::NonZero, ptr};

#[derive(Debug)]
pub(in crate::buffer::segments::raw) enum State<'d, Inline: Copy, Ranges: Copy> {
    Contiguous {
        owner: segments::raw::Run<'d>,
        inline: Inline,
    },
    Ranges {
        owner: ranges::raw::Owned<'d>,
        ranges: Ranges,
    },
    Plain {
        root: mem::raw::Owner<segments::raw::Plain<'d>>,
        key: segments::raw::Key,
    },
    Ranged {
        root: mem::raw::Owner<segments::raw::Ranged<'d>>,
        key: segments::raw::Key,
        ranges: Ranges,
    },
}

impl<'d, R: Copy> State<'d, (), R> {
    unsafe fn pair<A, B>(
        output: *mut Self,
        left: &mut A,
        right: &mut B,
        ranges: R,
    ) -> Result<(), assembly::Error>
    where
        segments::raw::Part<'d>: From<A> + From<B>,
        segments::raw::Totals<NonZero<u32>>: for<'a> From<&'a A> + for<'b> From<&'b B>,
    {
        let total = segments::raw::Totals::<NonZero<u32>>::from(&*left)
            .try_join(segments::raw::Totals::from(&*right))
            .map_err(assembly::Error::Total)?;
        let root = segments::raw::Ranged::try_reserve(1, total.nodes)
            .map_err(assembly::Error::Metadata)?;
        let key = unsafe { super::initial_pair(root.get(), left, right, total) };
        unsafe { output.write(Self::Ranged { root, key, ranges }) };
        Ok(())
    }

    unsafe fn promote<const FRONT: bool>(
        output: *mut Self,
        root: &mut mem::raw::Owner<segments::raw::Plain<'d>>,
        key: &segments::raw::Key,
        value: &mut ranges::raw::Owned<'d>,
        ranges: R,
    ) -> Result<(), assembly::Error> {
        let old = unsafe { key.occupied() };
        let prior = segments::raw::Totals::<NonZero<u32>>::from(unsafe { root.get().totals(&old) });
        let added = segments::raw::Totals::from(&*value);
        let total = if FRONT {
            added.try_join(prior)
        } else {
            prior.try_join(added)
        }
        .map_err(assembly::Error::Total)?;
        let current = if FRONT { 1 } else { prior.nodes.get() };
        let fresh = segments::raw::Ranged::try_reserve(current, total.nodes)
            .map_err(assembly::Error::Metadata)?;
        let key = unsafe {
            super::promote_inline::<_, _, _, _, _, FRONT>(
                fresh.get(),
                root,
                &old,
                prior.nodes,
                value,
                total,
            )
        };
        unsafe {
            output.write(Self::Ranged {
                root: fresh,
                key,
                ranges,
            })
        };
        Ok(())
    }
    unsafe fn take_ranged(
        output: *mut Self,
        root: &mut mem::raw::Owner<segments::raw::Ranged<'d>>,
        key: &mut segments::raw::Key,
        ranges: R,
    ) {
        unsafe {
            output.write(Self::Ranged {
                root: ptr::read(root),
                key: ptr::read(key),
                ranges,
            })
        };
    }

    /// # Safety
    /// Success transfers every source field to the destination. The caller must leave the source uninitialized.
    pub(in crate::buffer::segments::raw) unsafe fn append(
        &mut self,
        source: &mut Self,
    ) -> Result<(), assembly::Error> {
        let output = ptr::from_mut(self);
        match (self, source) {
            (State::Contiguous { owner: left, .. }, State::Contiguous { owner: right, .. }) => {
                let prior = segments::raw::Totals::<()>::from(&*left);
                let added = segments::raw::Totals::<()>::from(&*right);
                let total = prior.try_join(added).map_err(assembly::Error::Total)?;
                let root = segments::raw::Plain::try_reserve(1, total.nodes)
                    .map_err(assembly::Error::Metadata)?;
                let key = unsafe { super::initial_pair(root.get(), left, right, total) };
                unsafe { ptr::write(output, State::Plain { root, key }) };
            }
            (
                Self::Contiguous { owner: left, .. },
                Self::Ranges {
                    owner: right,
                    ranges,
                },
            ) => unsafe {
                Self::pair(output, left, right, *ranges)?;
            },
            (
                Self::Ranges {
                    owner: left,
                    ranges,
                },
                Self::Contiguous { owner: right, .. },
            ) => unsafe {
                Self::pair(output, left, right, *ranges)?;
            },
            (
                Self::Ranges {
                    owner: left,
                    ranges,
                },
                Self::Ranges { owner: right, .. },
            ) => unsafe {
                Self::pair(output, left, right, *ranges)?;
            },
            (State::Plain { root, key }, State::Contiguous { owner: value, .. }) => {
                unsafe { super::grow_inline::<_, _, _, false>(root, key, value) }?;
            }
            (State::Contiguous { owner: value, .. }, State::Plain { root, key }) => {
                unsafe { super::grow_inline::<_, _, _, true>(root, key, value) }?;
                let root = unsafe { ptr::read(root) };
                let key = unsafe { ptr::read(key) };
                unsafe { ptr::write(output, State::Plain { root, key }) };
            }
            (
                State::Plain { root, key },
                State::Ranges {
                    owner: value,
                    ranges,
                },
            ) => {
                unsafe { Self::promote::<false>(output, root, key, value, *ranges) }?;
            }
            (
                State::Ranges {
                    owner: value,
                    ranges,
                },
                State::Plain { root, key },
            ) => {
                unsafe { Self::promote::<true>(output, root, key, value, *ranges) }?;
            }
            (State::Ranged { root, key, .. }, State::Contiguous { owner: value, .. }) => {
                unsafe { super::grow_inline::<_, _, _, false>(root, key, value) }?;
            }
            (State::Contiguous { owner: value, .. }, State::Ranged { root, key, ranges }) => {
                unsafe { super::grow_inline::<_, _, _, true>(root, key, value) }?;
                unsafe { Self::take_ranged(output, root, key, *ranges) };
            }
            (State::Ranged { root, key, .. }, State::Ranges { owner: value, .. }) => {
                unsafe { super::grow_inline::<_, _, _, false>(root, key, value) }?;
            }
            (
                State::Ranges {
                    owner: value,
                    ranges,
                },
                State::Ranged { root, key, .. },
            ) => {
                unsafe { super::grow_inline::<_, _, _, true>(root, key, value) }?;
                unsafe { Self::take_ranged(output, root, key, *ranges) };
            }
            (
                State::Plain {
                    root: leftroot,
                    key: left_key,
                },
                State::Plain {
                    root: rightptr,
                    key: rightkey,
                },
            ) => {
                unsafe { super::grow_pair(leftroot, left_key, rightptr, rightkey) }?;
            }
            (
                State::Ranged {
                    root: leftroot,
                    key: left_key,
                    ..
                },
                State::Ranged {
                    root: rightptr,
                    key: rightkey,
                    ..
                },
            ) => {
                unsafe { super::grow_pair(leftroot, left_key, rightptr, rightkey) }?;
            }
            (
                State::Ranged { root, key, .. },
                State::Plain {
                    root: origin,
                    key: otherkey,
                },
            ) => {
                unsafe { super::grow_converted::<false>(root, key, origin, otherkey) }?;
            }
            (
                State::Plain {
                    root: origin,
                    key: otherkey,
                },
                State::Ranged { root, key, ranges },
            ) => {
                unsafe { super::grow_converted::<true>(root, key, origin, otherkey) }?;
                unsafe { Self::take_ranged(output, root, key, *ranges) };
            }
        }
        Ok(())
    }
}

impl<'d, I: Copy> State<'d, I, Infallible> {
    pub(in crate::buffer::segments::raw) unsafe fn join<J: Copy>(
        &mut self,
        source: &mut segments::raw::Data<'d, J, Infallible>,
        root: &segments::raw::Plain<'d>,
    ) -> Result<(), segments::Error> {
        let target = ptr::from_mut(&mut *self);
        match self {
            State::Plain { key, .. } => {
                return unsafe { super::append_input::<0, J>(root, key, source) };
            }
            State::Contiguous { owner: left, .. } => match &mut source.state {
                State::Plain {
                    root: input,
                    key: incoming,
                } => {
                    let right = unsafe { incoming.occupied() };
                    let total = segments::raw::Totals::<()>::from(&*left)
                        .try_join(unsafe { root.totals(&right) })?;
                    let row = right.row();
                    super::admit::<_, _, 1>(root, [capacity::Count::new(1)], row, total.nodes)?;
                    let index = unsafe {
                        linked::raw::Vacant::insert_one(&root.nodes, ptr::read(left)).into_index()
                    };
                    let links = unsafe { ends::Exclusive::from_ends(index, index) };
                    unsafe {
                        super::append_links::<_, _, true>(
                            root,
                            incoming,
                            Some(&right),
                            links,
                            total,
                            row,
                        );
                    }
                    let output = State::Plain {
                        root: unsafe { ptr::read(input) },
                        key: unsafe { ptr::read(incoming) },
                    };
                    unsafe { ptr::write(target, output) };
                }
                State::Contiguous { owner: right, .. } => {
                    let total = segments::raw::Totals::<()>::from(&*left)
                        .try_join(segments::raw::Totals::<()>::from(&*right))?;
                    super::admit::<_, _, 1>(root, [capacity::Count::new(2)], None, total.nodes)?;
                    let edge = root.try_hold().map_err(segments::Error::Retain)?;
                    let key = unsafe { super::initial_pair(root, left, right, total) };
                    unsafe { ptr::write(target, State::Plain { root: edge, key }) };
                }
                State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match *ranges {},
            },
            State::Ranges { ranges, .. } | State::Ranged { ranges, .. } => match *ranges {},
        }
        Ok(())
    }
}
