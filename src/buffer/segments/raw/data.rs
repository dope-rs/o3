use crate::{
    alloc, base,
    buffer::{
        self,
        hold::Charge,
        resident,
        segments::{assembly, ranges, scatter},
        storage,
    },
    mem::{self, Rejected, slot},
};
use std::{
    convert::Infallible,
    mem::{ManuallyDrop, MaybeUninit, take},
    num::NonZero,
    ops::ControlFlow,
    ptr,
};

#[derive(Debug)]
pub struct Data<'d, Inline: Copy = (), Ranges: Copy = ()> {
    pub(super) state: super::State<'d, Inline, Ranges>,
}

impl<'d, R: Copy> From<super::Part<'d, R>> for Data<'d, (), R> {
    fn from(part: super::Part<'d, R>) -> Self {
        Self {
            state: match part {
                super::Part::Contiguous(owner) => super::State::Contiguous { owner, inline: () },
                super::Part::Ranges(owner, ranges) => super::State::Ranges { owner, ranges },
            },
        }
    }
}

impl<'a, 'd: 'a, I: Copy + 'a, R: Copy + 'a> From<slot::Occupied<'a, Option<Data<'d, I, R>>>>
    for Option<Data<'d, I, R>>
{
    fn from(owner: slot::Occupied<'a, Self>) -> Self {
        owner.into_inner()
    }
}

impl<'d, R: Copy> Data<'d, (), R> {
    pub fn new(owner: storage::Shared<resident::State<'d>>) -> Option<Self> {
        storage::NonEmpty::try_new(owner).ok().map(Self::from)
    }

    pub fn try_extend(
        target: &mut Option<Data<'d, (), R>>,
        source: Data<'d, (), R>,
    ) -> Result<(), Rejected<Data<'d, (), R>, assembly::Error>> {
        match target {
            Some(target) => {
                let mut source = ManuallyDrop::new(source);
                match unsafe { target.state.append(&mut source.state) } {
                    Ok(()) => Ok(()),
                    Err(error) => Err(Rejected::new(ManuallyDrop::into_inner(source), error)),
                }
            }
            None => {
                *target = Some(source);
                Ok(())
            }
        }
    }

    /// # Safety
    /// len is this unchanged Data's first-span length, or zero if empty.
    /// Every target sum fits the original outstanding admission.
    pub unsafe fn pop_front<const N: usize>(
        source: &mut Option<Self>,
        len: usize,
        mut targets: [&mut Charge; N],
    ) -> usize {
        let Some(data) = source.as_mut() else {
            return 0;
        };
        let len = unsafe { NonZero::new_unchecked(len) };
        let resident = match &mut data.state {
            super::State::Contiguous { owner, .. } => {
                let resident = buffer::Residency::resident(owner);
                *source = None;
                resident
            }
            super::State::Ranges { owner, .. } => {
                if super::Front(owner, len).pop().is_continue() {
                    if N != 0 && buffer::Residency::resident(owner) != 0 {
                        for target in targets {
                            super::add_charge(target, len.get(), 0, 0);
                        }
                    }
                    return 0;
                }
                let resident = buffer::Residency::resident(owner);
                *source = None;
                resident
            }
            super::State::Plain(held) => {
                let (next, resident) = unsafe { held.front().pop(len) };
                if let ControlFlow::Break(tail) = next {
                    unsafe {
                        super::Held::replace(ptr::read(&held.root), tail.map(Self::from), source)
                    };
                }
                resident
            }
            super::State::Ranged(held, ranges) => {
                let (next, resident) = unsafe { held.front().pop(len, &mut targets) };
                if let ControlFlow::Break(tail) = next {
                    let tail = tail.map(|part| super::into_inline(part, *ranges));
                    unsafe { super::Held::replace(ptr::read(&held.root), tail, source) };
                }
                resident
            }
        };
        if N != 0 && resident != 0 {
            for target in targets {
                super::add_charge(target, len.get(), resident, 1);
            }
        }
        resident
    }
}

impl<'d, R: Copy> From<super::Run<'d>> for Data<'d, (), R> {
    fn from(owner: super::Run<'d>) -> Self {
        Self {
            state: super::State::Contiguous { owner, inline: () },
        }
    }
}

impl<'d, I: Copy, R: Copy> Data<'d, I, R> {
    pub fn into_inline(self) -> Data<'d, (), R> {
        Data {
            state: match self.state {
                super::State::Contiguous { owner, .. } => {
                    super::State::Contiguous { owner, inline: () }
                }
                super::State::Ranges { owner, ranges } => super::State::Ranges { owner, ranges },
                super::State::Plain(held) => super::State::Plain(held),
                super::State::Ranged(held, ranges) => super::State::Ranged(held, ranges),
            },
        }
    }

    /// # Safety
    /// Position is fresh or rebased within this unchanged owner; surviving ranges stay valid.
    /// Offset is below this owner's nonzero length.
    pub unsafe fn resume<'a>(
        &'a self,
        position: &mut scatter::raw::Position,
        offset: usize,
    ) -> super::Cursor<'a, 'd, R> {
        // SAFETY: the caller admits this offset and checkpoint for the same owner.
        unsafe { super::Cursor::at::<true, I>(self, position, offset) }
    }

    /// # Safety
    /// Every component sum fits the original outstanding admission.
    pub unsafe fn release(source: slot::Occupied<'_, Self>, total: &mut Charge) {
        match source.into_inner().state {
            super::State::Contiguous { owner, .. } => super::charge(&owner, total),
            super::State::Ranges { owner, .. } => super::charge(&owner, total),
            super::State::Plain(held) => super::release_key(held, total),
            super::State::Ranged(held, _) => super::release_key(held, total),
        }
    }
}

impl<'d> From<Data<'d, (), Infallible>> for Data<'d> {
    fn from(source: Data<'d, (), Infallible>) -> Self {
        Self {
            state: match source.state {
                super::State::Contiguous { owner, inline: () } => {
                    super::State::Contiguous { owner, inline: () }
                }
                super::State::Plain(held) => super::State::Plain(held),
                super::State::Ranges { ranges, .. } | super::State::Ranged(_, ranges) => {
                    match ranges {}
                }
            },
        }
    }
}

impl<'d> From<ranges::Owned<'d>> for Data<'d> {
    fn from(owner: ranges::Owned<'d>) -> Self {
        Self {
            state: super::State::Ranges { owner, ranges: () },
        }
    }
}

impl<I: Copy, R: Copy> Data<'_, I, R> {
    pub fn len(&self) -> NonZero<usize> {
        self.state.totals()
    }

    pub fn count(&self) -> NonZero<u32> {
        self.state.totals()
    }

    /// Resident bytes (zero when elided), logical segments, and backing parts.
    pub fn measure<const RESIDENT: bool>(&self) -> (usize, NonZero<u32>, NonZero<u32>) {
        if RESIDENT {
            return self.state.totals();
        }
        let (count, parts) = self.state.totals();
        (0, count, parts)
    }

    pub fn front(&self) -> storage::NonEmpty<&[u8]> {
        match &self.state {
            super::State::Contiguous { owner, .. } => storage::NonEmpty::from_run(owner),
            super::State::Ranges { owner, .. } => storage::NonEmpty::from_range(owner),
            super::State::Plain(held) => {
                let index = super::Bound::from(held).head();
                storage::NonEmpty::from_run(unsafe { held.root.nodes.value(index) })
            }
            super::State::Ranged(held, _) => {
                let index = super::Bound::from(held).head();
                unsafe { held.root.nodes.value(index) }.first()
            }
        }
    }

    pub fn contiguous(&self) -> Option<&[u8]> {
        match &self.state {
            super::State::Contiguous { owner, .. } => Some(owner.as_ref()),
            super::State::Ranges { owner, .. } => owner.contiguous(),
            super::State::Plain(super::Held { root, key }) => match key.decode() {
                super::Occupied::Single(index) => Some(unsafe { root.nodes.value(index) }.as_ref()),
                super::Occupied::Multi(_) => None,
            },
            super::State::Ranged(super::Held { root, key }, _) => match key.decode() {
                super::Occupied::Single(index) => match unsafe { root.nodes.value(index) } {
                    super::Part::Contiguous(owner) => Some(owner.as_ref()),
                    super::Part::Ranges(owner, _) => owner.contiguous(),
                },
                super::Occupied::Multi(_) => None,
            },
        }
    }

    pub fn write_charge<'out>(&self, out: &'out mut MaybeUninit<Charge>) -> &'out mut Charge {
        let (logical, resident) = match &self.state {
            super::State::Contiguous { owner, .. } => {
                (owner.len().get(), buffer::Residency::resident(owner))
            }
            super::State::Ranges { owner, .. } => {
                (owner.len.get(), buffer::Residency::resident(owner))
            }
            super::State::Plain(held) => return super::charge_key(held, out),
            super::State::Ranged(held, _) => return super::charge_key(held, out),
        };
        out.write(Charge::from_owner(logical, resident))
    }
}

impl<I: Copy, R: Copy> buffer::Residency for Data<'_, I, R> {
    fn resident(&self) -> usize {
        self.state.totals()
    }
}

impl<'d> Data<'d, (), Infallible> {
    /// # Safety
    /// amount is a positive strict prefix of this unchanged source. N is zero
    /// or one. The exclusive loan lasts through admission and final consumption.
    pub unsafe fn cut<const N: usize>(&mut self, amount: NonZero<usize>) -> super::Cut<'_, 'd, N> {
        unsafe {
            super::Cut::new(super::Proper {
                source: self,
                amount,
            })
        }
    }

    /// # Safety
    /// offset is strictly below this unchanged source's length. Every target sum
    /// fits the original outstanding admission.
    pub unsafe fn pop_prefix<const N: usize>(
        source: &mut Self,
        offset: &mut usize,
        targets: [&mut Charge; N],
    ) -> (usize, usize) {
        if *offset == 0 {
            return (0, 0);
        }
        let super::State::Plain(held) = &mut source.state else {
            return (0, 0);
        };
        let (tail, released) = unsafe { held.front().prefix(offset, targets) };
        if let Some(run) = tail {
            unsafe { super::Held::replace(ptr::read(&held.root), Self::from(run), source) };
        }
        released
    }
}

impl<'d, I: Copy, R: Copy> buffer::raw::Chunks for Data<'d, I, R> {
    type Cursor<'a>
        = super::Cursor<'a, 'd, R>
    where
        Self: 'a;

    fn len(&self) -> usize {
        Data::len(self).get()
    }

    fn chunks(&self) -> Self::Cursor<'_> {
        unsafe { super::Cursor::at::<false, I>(self, &mut scatter::raw::Position::new(), 0) }
    }
}

impl<'a, 'd, I: Copy, R: Copy> IntoIterator for &'a Data<'d, I, R> {
    type Item = &'a [u8];
    type IntoIter = super::Iter<'a, 'd, I, R>;

    fn into_iter(self) -> Self::IntoIter {
        super::Iter::from(self)
    }
}

impl<'d, I: Copy> Data<'d, I, Infallible> {
    pub fn try_join<J: Copy + mem::raw::Convert<I>>(
        target: &mut Option<Data<'d, I, Infallible>>,
        source: Data<'d, J, Infallible>,
        root: &super::Plain<'d>,
    ) -> Result<(), Rejected<Data<'d, J, Infallible>, super::JoinError>> {
        let Some(target) = target else {
            let state = match source.state {
                super::State::Contiguous { owner, inline } => super::State::Contiguous {
                    owner,
                    inline: mem::raw::Convert::into(inline),
                },
                super::State::Plain(held) => {
                    if let Err(error) = held.admit(root) {
                        let state = super::State::Plain(held);
                        return Err(Rejected::new(Data { state }, error));
                    }
                    super::State::Plain(held)
                }
                super::State::Ranges { ranges, .. } | super::State::Ranged(_, ranges) => {
                    match ranges {}
                }
            };
            *target = Some(Data { state });
            return Ok(());
        };
        let mut source = ManuallyDrop::new(source);
        match unsafe { target.state.join(&mut source, root) } {
            Ok(()) => Ok(()),
            Err(error) => Err(Rejected::new(ManuallyDrop::into_inner(source), error)),
        }
    }
}

impl<'d> Data<'d> {
    pub fn try_page<'a, N: buffer::raw::Length, E>(
        source: &mut Option<Data<'d>>,
        page: super::Selected<'a, '_, N>,
    ) -> Result<super::Page<'a, 'd, N>, E>
    where
        E: From<alloc::Error> + From<assembly::Error>,
    {
        let (page, spans, len) = page.0.into_parts();
        let len = unsafe { NonZero::new_unchecked(len) };
        // SAFETY: this nonempty Set admitted the complete u32 range count.
        let logical = unsafe { NonZero::new_unchecked(spans.len() as u32) };
        let last = if let &[(start, end)] = spans {
            let mut owner = take(page).freeze();
            buffer::raw::Store::project(unsafe {
                buffer::raw::Input::from_parts(&mut owner, start.into_usize()..end.into_usize())
            });
            let input = unsafe { buffer::raw::Input::from_parts(owner, len) };
            base::Either::Left(storage::NonEmpty::projected(input).into())
        } else {
            let owner = ranges::Header::try_freeze(page)?;
            base::Either::Right(unsafe {
                buffer::raw::Input::from_parts(owner, super::Spans(spans))
            })
        };
        let prior: super::Totals<NonZero<u32>> = match source.as_ref() {
            None => {
                // SAFETY: this nonempty Set admitted its positive exact byte sum.
                let proof = (len, logical, NonZero::<u32>::MIN);
                return Ok(super::Page((None, last), proof));
            }
            Some(source) => source.state.totals(),
        };
        let resident = match &last {
            base::Either::Left(owner) => buffer::Residency::resident(owner),
            base::Either::Right(input) => buffer::Residency::resident(input.as_parts().0.source()),
        };
        let added = super::Totals {
            nodes: NonZero::<u32>::MIN,
            logical,
            len,
            resident,
        };
        let total = prior.try_join(added).map_err(assembly::Error::Total)?;
        // SAFETY: the nonempty page contributes positive bytes to this checked sum.
        let proof = (total.len, total.logical, total.nodes);
        let source = (source.take(), last);
        Ok(super::Page(source, proof))
    }
}
