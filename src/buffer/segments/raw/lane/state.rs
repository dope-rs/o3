use crate::{
    buffer::segments::{self, assembly, ranges},
    depot::capacity,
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
    Plain(segments::raw::Held<segments::raw::Run<'d>>),
    Ranged(
        segments::raw::Held<segments::raw::Part<'d>, NonZero<u32>>,
        Ranges,
    ),
}

impl<'d, I: Copy, R: Copy> State<'d, I, R> {
    unsafe fn take_plain(
        output: *mut Self,
        held: &mut segments::raw::Held<segments::raw::Run<'d>>,
    ) {
        unsafe { output.write(Self::Plain(ptr::read(held))) };
    }

    pub(in crate::buffer::segments::raw) fn totals<T: segments::raw::Total>(&self) -> T {
        match self {
            Self::Contiguous { owner, .. } => T::of(owner),
            Self::Ranges { owner, .. } => T::of(owner),
            Self::Plain(held) => segments::raw::Bound::from(held).total(),
            Self::Ranged(held, _) => segments::raw::Bound::from(held).total(),
        }
    }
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
        let key = unsafe { super::initial_pair(&*root, left, right, total) };
        unsafe { output.write(Self::Ranged(segments::raw::Held { root, key }, ranges)) };
        Ok(())
    }

    unsafe fn promote<const FRONT: bool>(
        output: *mut Self,
        held: &mut segments::raw::Held<segments::raw::Run<'d>>,
        value: &mut ranges::raw::Owned<'d>,
        ranges: R,
    ) -> Result<(), assembly::Error> {
        let old = segments::raw::Bound::from(&*held);
        let prior = segments::raw::Totals::<NonZero<u32>>::from(old.totals());
        let added = segments::raw::Totals::from(&*value);
        let total = if FRONT {
            added.try_join(prior)
        } else {
            prior.try_join(added)
        }
        .map_err(assembly::Error::Total)?;
        let current = if FRONT { 1 } else { prior.nodes.get() };
        let root = segments::raw::Ranged::try_reserve(current, total.nodes)
            .map_err(assembly::Error::Metadata)?;
        let old = old.state;
        let key = unsafe {
            super::promote_inline::<_, _, _, _, _, FRONT>(
                &*root,
                &mut held.root,
                &old,
                prior.nodes,
                value,
                total,
            )
        };
        unsafe { output.write(Self::Ranged(segments::raw::Held { root, key }, ranges)) };
        Ok(())
    }

    unsafe fn take_ranged(
        output: *mut Self,
        held: &mut segments::raw::Held<segments::raw::Part<'d>, NonZero<u32>>,
        ranges: R,
    ) {
        unsafe { output.write(Self::Ranged(ptr::read(held), ranges)) };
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
                let key = unsafe { super::initial_pair(&*root, left, right, total) };
                unsafe { ptr::write(output, State::Plain(segments::raw::Held { root, key })) };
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
            (State::Plain(held), State::Contiguous { owner: value, .. }) => {
                unsafe { super::grow_inline::<_, _, _, false>(held, value) }?;
            }
            (State::Contiguous { owner: value, .. }, State::Plain(held)) => {
                unsafe { super::grow_inline::<_, _, _, true>(held, value) }?;
                unsafe { Self::take_plain(output, held) };
            }
            (
                State::Plain(held),
                State::Ranges {
                    owner: value,
                    ranges,
                },
            ) => {
                unsafe { Self::promote::<false>(output, held, value, *ranges) }?;
            }
            (
                State::Ranges {
                    owner: value,
                    ranges,
                },
                State::Plain(held),
            ) => {
                unsafe { Self::promote::<true>(output, held, value, *ranges) }?;
            }
            (State::Ranged(held, _), State::Contiguous { owner: value, .. }) => {
                unsafe { super::grow_inline::<_, _, _, false>(held, value) }?;
            }
            (State::Contiguous { owner: value, .. }, State::Ranged(held, ranges)) => {
                unsafe { super::grow_inline::<_, _, _, true>(held, value) }?;
                unsafe { Self::take_ranged(output, held, *ranges) };
            }
            (State::Ranged(held, _), State::Ranges { owner: value, .. }) => {
                unsafe { super::grow_inline::<_, _, _, false>(held, value) }?;
            }
            (
                State::Ranges {
                    owner: value,
                    ranges,
                },
                State::Ranged(held, _),
            ) => {
                unsafe { super::grow_inline::<_, _, _, true>(held, value) }?;
                unsafe { Self::take_ranged(output, held, *ranges) };
            }
            (State::Plain(left), State::Plain(right)) => {
                unsafe { super::grow_pair(left, right) }?;
            }
            (State::Ranged(left, _), State::Ranged(right, _)) => {
                unsafe { super::grow_pair(left, right) }?;
            }
            (State::Ranged(held, _), State::Plain(origin)) => {
                unsafe { super::grow_converted::<false>(held, origin) }?;
            }
            (State::Plain(origin), State::Ranged(held, ranges)) => {
                unsafe { super::grow_converted::<true>(held, origin) }?;
                unsafe { Self::take_ranged(output, held, *ranges) };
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
            State::Plain(held) => {
                let left = held.key.decode();
                return unsafe {
                    super::append_input::<0, J>(root, &mut held.key, Some(left), source)
                };
            }
            State::Contiguous { owner: left, .. } => match &mut source.state {
                State::Plain(incoming) => {
                    let right = incoming.key.decode();
                    let added = segments::raw::Totals::<()>::from(&*left);
                    unsafe {
                        super::append_one::<_, _, _, true>(
                            root,
                            &mut incoming.key,
                            right,
                            left,
                            added,
                        )
                    }?
                    .map_err(|short| short.space)?;
                    unsafe { Self::take_plain(target, incoming) };
                }
                State::Contiguous { owner: right, .. } => {
                    let total = segments::raw::Totals::<()>::from(&*left)
                        .try_join(segments::raw::Totals::<()>::from(&*right))?;
                    root.admit(capacity::Count::new(2), true)?;
                    let edge = root.try_hold().map_err(segments::Error::Retain)?;
                    let key = unsafe { super::initial_pair(root, left, right, total) };
                    unsafe {
                        ptr::write(
                            target,
                            State::Plain(segments::raw::Held { root: edge, key }),
                        )
                    };
                }
                State::Ranges { ranges, .. } | State::Ranged(_, ranges) => match *ranges {},
            },
            State::Ranges { ranges, .. } | State::Ranged(_, ranges) => match *ranges {},
        }
        Ok(())
    }
}
