use crate::{
    buffer::segments::{self, assembly, ranges},
    depot::capacity,
    mem::slot,
};
use std::{convert::Infallible, num::NonZero};

#[derive(Debug)]
pub(in crate::buffer::segments::raw) enum State<'d, Inline: Copy, Ranges: Copy> {
    Contiguous {
        owner: segments::raw::Run<'d>,
        inline: Inline,
    },
    Ranges {
        owner: ranges::Owned<'d>,
        ranges: Ranges,
    },
    Plain(segments::raw::Held<segments::raw::Run<'d>>),
    Ranged(
        segments::raw::Held<segments::raw::Part<'d>, NonZero<u32>>,
        Ranges,
    ),
}

impl<'d, I: Copy, R: Copy> State<'d, I, R> {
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
    unsafe fn pair<A, B, T: From<A> + From<B>, L: segments::raw::Logical>(
        left: &mut A,
        right: &mut B,
    ) -> Result<segments::raw::Held<T, L>, assembly::Error>
    where
        segments::raw::Totals<L>: for<'a> From<&'a A> + for<'b> From<&'b B>,
    {
        let total = segments::raw::Totals::<L>::from(&*left)
            .try_join(segments::raw::Totals::from(&*right))
            .map_err(assembly::Error::Total)?;
        let root = segments::raw::Header::<T, L>::try_reserve(1, total.nodes)
            .map_err(assembly::Error::Metadata)?;
        let left = unsafe { slot::raw::Guard::occupied(left) }.into_inner();
        let right = unsafe { slot::raw::Guard::occupied(right) }.into_inner();
        let key = unsafe { super::initial_pair(&*root, left, right, total) };
        Ok(segments::raw::Held { root, key })
    }

    unsafe fn promote<const FRONT: bool>(
        held: &mut segments::raw::Held<segments::raw::Run<'d>>,
        value: &mut ranges::Owned<'d>,
        ranges: R,
    ) -> Result<Self, assembly::Error> {
        let old = segments::raw::Bound::from(&*held);
        let prior = segments::raw::Totals::<NonZero<u32>>::from(old.totals());
        let added = segments::raw::Totals::from(&*value);
        let total = prior
            .try_ordered::<FRONT>(added)
            .map_err(assembly::Error::Total)?;
        let current = if FRONT { 1 } else { prior.nodes.get() };
        let root = segments::raw::Ranged::try_reserve(current, total.nodes)
            .map_err(assembly::Error::Metadata)?;
        let old = old.state;
        let key = unsafe {
            super::promote_inline::<_, _, _, _, _, FRONT>(
                &*root,
                slot::raw::Guard::occupied(held).into_inner(),
                &old,
                prior.nodes,
                value,
                total,
            )
        };
        Ok(Self::Ranged(segments::raw::Held { root, key }, ranges))
    }

    /// # Safety
    /// Success transfers every source field to the destination. The caller must leave the source uninitialized.
    pub(in crate::buffer::segments::raw) unsafe fn append(
        &mut self,
        source: &mut Self,
    ) -> Result<(), assembly::Error> {
        let mut place = unsafe { slot::raw::Guard::occupied(self) }.into_uninit();
        let target = unsafe { place.get_mut().assume_init_mut() };
        let next = match (target, source) {
            (State::Contiguous { owner: left, .. }, State::Contiguous { owner: right, .. }) => {
                Self::Plain(unsafe { Self::pair(left, right) }?)
            }
            (
                Self::Contiguous { owner: left, .. },
                Self::Ranges {
                    owner: right,
                    ranges,
                },
            ) => Self::Ranged(unsafe { Self::pair(left, right) }?, *ranges),
            (
                Self::Ranges {
                    owner: left,
                    ranges,
                },
                Self::Contiguous { owner: right, .. },
            ) => Self::Ranged(unsafe { Self::pair(left, right) }?, *ranges),
            (
                Self::Ranges {
                    owner: left,
                    ranges,
                },
                Self::Ranges { owner: right, .. },
            ) => Self::Ranged(unsafe { Self::pair(left, right) }?, *ranges),
            (State::Plain(held), State::Contiguous { owner: value, .. }) => {
                return unsafe { super::grow_inline::<_, _, _, false>(held, value) };
            }
            (State::Contiguous { owner: value, .. }, State::Plain(held)) => {
                unsafe { super::grow_inline::<_, _, _, true>(held, value) }?;
                Self::Plain(unsafe { slot::raw::Guard::occupied(held) }.into_inner())
            }
            (
                State::Plain(held),
                State::Ranges {
                    owner: value,
                    ranges,
                },
            ) => unsafe { Self::promote::<false>(held, value, *ranges) }?,
            (
                State::Ranges {
                    owner: value,
                    ranges,
                },
                State::Plain(held),
            ) => unsafe { Self::promote::<true>(held, value, *ranges) }?,
            (State::Ranged(held, _), State::Contiguous { owner: value, .. }) => {
                return unsafe { super::grow_inline::<_, _, _, false>(held, value) };
            }
            (State::Contiguous { owner: value, .. }, State::Ranged(held, ranges)) => {
                unsafe { super::grow_inline::<_, _, _, true>(held, value) }?;
                Self::Ranged(
                    unsafe { slot::raw::Guard::occupied(held) }.into_inner(),
                    *ranges,
                )
            }
            (State::Ranged(held, _), State::Ranges { owner: value, .. }) => {
                return unsafe { super::grow_inline::<_, _, _, false>(held, value) };
            }
            (
                State::Ranges {
                    owner: value,
                    ranges,
                },
                State::Ranged(held, _),
            ) => {
                unsafe { super::grow_inline::<_, _, _, true>(held, value) }?;
                Self::Ranged(
                    unsafe { slot::raw::Guard::occupied(held) }.into_inner(),
                    *ranges,
                )
            }
            (State::Plain(left), State::Plain(right)) => {
                return unsafe { super::grow_pair(left, right) };
            }
            (State::Ranged(left, _), State::Ranged(right, _)) => {
                return unsafe { super::grow_pair(left, right) };
            }
            (State::Ranged(held, _), State::Plain(origin)) => {
                return unsafe { super::grow_converted::<false>(held, origin) };
            }
            (State::Plain(origin), State::Ranged(held, ranges)) => {
                unsafe { super::grow_converted::<true>(held, origin) }?;
                Self::Ranged(
                    unsafe { slot::raw::Guard::occupied(held) }.into_inner(),
                    *ranges,
                )
            }
        };
        place.insert(next).detach();
        Ok(())
    }
}

impl<'d, I: Copy> State<'d, I, Infallible> {
    pub(in crate::buffer::segments::raw) unsafe fn join<J: Copy>(
        &mut self,
        source: &mut segments::raw::Data<'d, J, Infallible>,
        root: &segments::raw::Plain<'d>,
    ) -> Result<(), segments::raw::JoinError> {
        let mut place = unsafe { slot::raw::Guard::occupied(self) }.into_uninit();
        let target = unsafe { place.get_mut().assume_init_mut() };
        let next = match target {
            State::Plain(held) => {
                held.admit(root)?;
                return match &mut source.state {
                    State::Plain(origin) => {
                        origin.admit(root)?;
                        unsafe { super::join_plain(held, slot::raw::Guard::occupied(origin)) }
                            .map_err(segments::raw::JoinError::Segments)
                    }
                    State::Contiguous { owner, .. } => {
                        let left = super::Bound {
                            root,
                            state: held.key.decode(),
                        };
                        let added = segments::raw::Totals::from(&*owner);
                        let value = unsafe { slot::raw::Guard::occupied(owner) };
                        unsafe {
                            super::append_one::<_, _, _, false>(left, &mut held.key, value, added)
                        }
                        .map_err(segments::Error::from)?
                        .map_err(|short| segments::raw::JoinError::Segments(short.space.into()))
                    }
                    State::Ranges { ranges, .. } | State::Ranged(_, ranges) => match *ranges {},
                };
            }
            State::Contiguous { owner: left, .. } => match &mut source.state {
                State::Plain(incoming) => {
                    incoming.admit(root)?;
                    let right = super::Bound {
                        root,
                        state: incoming.key.decode(),
                    };
                    let added = segments::raw::Totals::<()>::from(&*left);
                    unsafe {
                        super::append_one::<_, _, _, true>(
                            right,
                            &mut incoming.key,
                            slot::raw::Guard::occupied(left),
                            added,
                        )
                    }
                    .map_err(segments::Error::from)?
                    .map_err(|short| segments::Error::from(short.space))?;
                    Self::Plain(unsafe { slot::raw::Guard::occupied(incoming) }.into_inner())
                }
                State::Contiguous { owner: right, .. } => {
                    let total = segments::raw::Totals::<()>::from(&*left)
                        .try_join(segments::raw::Totals::<()>::from(&*right))
                        .map_err(segments::Error::from)?;
                    root.admit(capacity::Count::new(2), true)
                        .map_err(segments::Error::from)?;
                    let edge = root.try_hold().map_err(segments::Error::Retain)?;
                    let left = unsafe { slot::raw::Guard::occupied(left) }.into_inner();
                    let right = unsafe { slot::raw::Guard::occupied(right) }.into_inner();
                    let key = unsafe { super::initial_pair(root, left, right, total) };
                    State::Plain(segments::raw::Held { root: edge, key })
                }
                State::Ranges { ranges, .. } | State::Ranged(_, ranges) => match *ranges {},
            },
            State::Ranges { ranges, .. } | State::Ranged(_, ranges) => match *ranges {},
        };
        place.insert(next).detach();
        Ok(())
    }
}
