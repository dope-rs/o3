use crate::{
    alloc, base,
    buffer::{
        self,
        hold::{self, Charge},
        resident,
        segments::{self, assembly, ranges, scatter},
        storage,
    },
    mem::{self, Rejected, slot},
};
use std::{convert::Infallible, mem::ManuallyDrop, num::NonZero, ptr};

mod retire;

#[derive(Debug)]
pub struct Data<'d, Inline: Copy = (), Ranges: Copy = ()> {
    pub(super) state: super::State<'d, Inline, Ranges>,
}

impl<I: Copy, R: Copy> Drop for Data<'_, I, R> {
    fn drop(&mut self) {
        match &self.state {
            super::State::Contiguous { .. } | super::State::Ranges { .. } => {}
            super::State::Plain { root, key } => unsafe { key.clear(root.get()) },
            super::State::Ranged { root, key, .. } => unsafe { key.clear(root.get()) },
        }
    }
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
        let output = ptr::from_mut(source);
        let Some(source) = source.as_mut() else {
            return 0;
        };
        let state = ptr::addr_of_mut!(source.state);
        let resident = match &mut source.state {
            super::State::Contiguous { owner, .. } => {
                let resident = buffer::Residency::resident(owner);
                unsafe {
                    ptr::drop_in_place(source);
                    ptr::write(output, None);
                }
                resident
            }
            super::State::Ranges { owner, .. } => {
                if owner.pop_front().is_continue() {
                    if N != 0 && owner.resident() != 0 {
                        for target in targets {
                            super::add_charge(target, len, 0, 0);
                        }
                    }
                    return 0;
                }
                let resident = owner.resident();
                unsafe {
                    ptr::drop_in_place(source);
                    ptr::write(output, None);
                }
                resident
            }
            super::State::Plain { root, key } => unsafe {
                retire::pop_first(root, key, state, output, len)
            },
            super::State::Ranged { root, key, ranges } => unsafe {
                retire::pop_ranged(root, key, *ranges, output, len, &mut targets)
            },
        };
        if N != 0 && resident != 0 {
            for target in targets {
                super::add_charge(target, len, resident, 1);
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
        let source = ManuallyDrop::new(self);
        Data {
            state: match unsafe { ptr::read(&source.state) } {
                super::State::Contiguous { owner, .. } => {
                    super::State::Contiguous { owner, inline: () }
                }
                super::State::Ranges { owner, ranges } => super::State::Ranges { owner, ranges },
                super::State::Plain { root, key } => super::State::Plain { root, key },
                super::State::Ranged { root, key, ranges } => {
                    super::State::Ranged { root, key, ranges }
                }
            },
        }
    }

    /// # Safety
    /// Position is fresh or rebased within this unchanged owner; surviving ranges stay valid.
    /// Offset is below nonempty len, or zero for an empty owner.
    pub unsafe fn resume<'a>(
        &'a self,
        position: &mut scatter::raw::Position,
        offset: usize,
    ) -> super::Cursor<'a, 'd, R> {
        if offset < position.start {
            *position = scatter::raw::Position::new();
        }
        unsafe { super::Cursor::resume(self, position, offset) }
    }

    /// # Safety
    /// Every component sum fits the original outstanding admission.
    pub unsafe fn release(source: slot::Occupied<'_, Self>, total: &mut Charge) {
        let mut place = source.into_uninit();
        let source = unsafe { place.get_mut().assume_init_mut() };
        match &mut source.state {
            super::State::Contiguous { owner, .. } => {
                super::Group::<()>::Contiguous(owner).charge(total);
                unsafe { ptr::drop_in_place(owner) };
            }
            super::State::Ranges { owner, ranges } => {
                super::Group::Ranges(owner, *ranges).charge(total);
                unsafe { ptr::drop_in_place(owner) };
            }
            super::State::Plain { root, key } => unsafe { super::release_key(root, key, total) },
            super::State::Ranged { root, key, .. } => unsafe {
                super::release_key(root, key, total)
            },
        }
    }
}

impl<'d> From<Data<'d, (), Infallible>> for Data<'d> {
    fn from(source: Data<'d, (), Infallible>) -> Self {
        let source = ManuallyDrop::new(source);
        Self {
            state: match unsafe { ptr::read(&source.state) } {
                super::State::Contiguous { owner, inline: () } => {
                    super::State::Contiguous { owner, inline: () }
                }
                super::State::Plain { root, key } => super::State::Plain { root, key },
                super::State::Ranges { ranges, .. } | super::State::Ranged { ranges, .. } => {
                    match ranges {}
                }
            },
        }
    }
}

impl<'d> From<ranges::raw::Owned<'d>> for Data<'d> {
    fn from(owner: ranges::raw::Owned<'d>) -> Self {
        Self {
            state: super::State::Ranges { owner, ranges: () },
        }
    }
}

impl<I: Copy, R: Copy> Data<'_, I, R> {
    pub fn len(&self) -> NonZero<usize> {
        match &self.state {
            super::State::Contiguous { owner, .. } => owner.len(),
            super::State::Ranges { owner, .. } => owner.len,
            super::State::Plain { root, key } => match unsafe { key.occupied() } {
                super::Occupied::Single(index) => unsafe { root.get().nodes.value(index) }.len(),
                super::Occupied::Multi(index) => unsafe { root.get().rows.value(index) }.totals.len,
            },
            super::State::Ranged { root, key, .. } => match unsafe { key.occupied() } {
                super::Occupied::Single(index) => unsafe { root.get().nodes.value(index) }.len(),
                super::Occupied::Multi(index) => unsafe { root.get().rows.value(index) }.totals.len,
            },
        }
    }

    pub fn count(&self) -> NonZero<u32> {
        match &self.state {
            super::State::Contiguous { .. } => NonZero::<u32>::MIN,
            super::State::Ranges { owner, .. } => owner.count(),
            super::State::Plain { root, key } => unsafe { root.get().node_count(key) },
            super::State::Ranged { root, key, .. } => match unsafe { key.occupied() } {
                super::Occupied::Single(index) => unsafe { root.get().nodes.value(index) }.count(),
                super::Occupied::Multi(index) => {
                    unsafe { root.get().rows.value(index) }.totals.logical
                }
            },
        }
    }

    pub fn part_count(&self) -> NonZero<u32> {
        match &self.state {
            super::State::Contiguous { .. } | super::State::Ranges { .. } => NonZero::<u32>::MIN,
            super::State::Plain { root, key } => unsafe { root.get().node_count(key) },
            super::State::Ranged { root, key, .. } => unsafe { root.get().node_count(key) },
        }
    }

    pub fn front(&self) -> storage::NonEmpty<&[u8]> {
        let bytes = match &self.state {
            super::State::Contiguous { owner, .. } => owner.as_ref(),
            super::State::Ranges { owner, .. } => owner.first(),
            super::State::Plain { root, key } => {
                let index = unsafe { key.occupied().head(root.get()) };
                unsafe { root.get().nodes.value(index) }.as_ref()
            }
            super::State::Ranged { root, key, .. } => {
                let index = unsafe { key.occupied().head(root.get()) };
                unsafe { root.get().nodes.value(index) }.first()
            }
        };
        // SAFETY: every stored node and range was issued with positive length.
        unsafe { storage::NonEmpty::assume(bytes) }
    }

    pub fn contiguous(&self) -> Option<&[u8]> {
        match &self.state {
            super::State::Contiguous { owner, .. } => Some(owner.as_ref()),
            super::State::Ranges { owner, .. } => owner.contiguous(),
            super::State::Plain { root, key } => match unsafe { key.occupied() } {
                super::Occupied::Single(index) => {
                    Some(unsafe { root.get().nodes.value(index) }.as_ref())
                }
                super::Occupied::Multi(_) => None,
            },
            super::State::Ranged { root, key, .. } => match unsafe { key.occupied() } {
                super::Occupied::Single(index) => match unsafe { root.get().nodes.value(index) } {
                    super::Part::Contiguous(owner) => Some(owner.as_ref()),
                    super::Part::Ranges(owner, _) => owner.contiguous(),
                },
                super::Occupied::Multi(_) => None,
            },
        }
    }

    pub fn charge(&self) -> Charge {
        let mut total = Charge::default();
        match &self.state {
            super::State::Contiguous { owner, .. } => {
                super::Group::<()>::Contiguous(owner).charge(&mut total)
            }
            super::State::Ranges { owner, ranges } => {
                super::Group::Ranges(owner, *ranges).charge(&mut total)
            }
            super::State::Plain { root, key } => unsafe {
                super::charge_key(root.get(), key, &mut total)
            },
            super::State::Ranged { root, key, .. } => unsafe {
                super::charge_key(root.get(), key, &mut total)
            },
        }
        total
    }
}

impl<I: Copy, R: Copy> buffer::Residency for Data<'_, I, R> {
    fn resident(&self) -> usize {
        match &self.state {
            super::State::Contiguous { owner, .. } => buffer::Residency::resident(owner),
            super::State::Ranges { owner, .. } => owner.resident(),
            super::State::Plain { root, key } => match unsafe { key.occupied() } {
                super::Occupied::Single(index) => {
                    buffer::Residency::resident(unsafe { root.get().nodes.value(index) })
                }
                super::Occupied::Multi(index) => {
                    unsafe { root.get().rows.value(index) }.totals.resident
                }
            },
            super::State::Ranged { root, key, .. } => match unsafe { key.occupied() } {
                super::Occupied::Single(index) => {
                    unsafe { root.get().nodes.value(index) }.resident()
                }
                super::Occupied::Multi(index) => {
                    unsafe { root.get().rows.value(index) }.totals.resident
                }
            },
        }
    }
}

impl<'d> Data<'d, (), Infallible> {
    /// # Safety
    /// amount is a positive strict prefix of this unchanged source. N is zero
    /// or one. The exclusive loan lasts through admission and final consumption.
    pub unsafe fn cut<const N: usize>(&mut self, amount: NonZero<usize>) -> super::Cut<'_, 'd, N> {
        unsafe { super::Cut::new(self, amount) }
    }

    /// # Safety
    /// offset is strictly below this unchanged source's length. Every target sum
    /// fits the original outstanding admission.
    pub unsafe fn pop_prefix<const N: usize>(
        source: &mut Self,
        offset: &mut usize,
        mut targets: [&mut Charge; N],
    ) -> (usize, usize) {
        let mut released = (0, 0);
        loop {
            let Some((len, resident)) = (unsafe { retire::pop_before(&mut source.state, offset) })
            else {
                return released;
            };
            if N != 0 && resident != 0 {
                for target in &mut targets {
                    super::add_charge(target, len, resident, 1);
                }
            }
            released.0 += resident;
            released.1 += 1;
        }
    }
}

unsafe impl<'d, I: Copy, R: Copy> buffer::raw::Chunks for Data<'d, I, R> {
    type Cursor<'a>
        = super::Cursor<'a, 'd, R>
    where
        Self: 'a;

    fn len(&self) -> usize {
        Data::len(self).get()
    }

    fn chunks(&self) -> Self::Cursor<'_> {
        super::Cursor::new(self)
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
    /// # Safety
    /// Both values and sole disjoint keys belong to root; no node or byte loans remain.
    pub unsafe fn try_join<J: Copy + mem::raw::Convert<I>>(
        target: &mut Option<Data<'d, I, Infallible>>,
        source: Data<'d, J, Infallible>,
        root: &super::Plain<'d>,
    ) -> Result<(), Rejected<Data<'d, J, Infallible>, segments::Error>> {
        let Some(target) = target else {
            let source = ManuallyDrop::new(source);
            let state = match unsafe { ptr::read(&source.state) } {
                super::State::Contiguous { owner, inline } => super::State::Contiguous {
                    owner,
                    inline: mem::raw::Convert::into(inline),
                },
                super::State::Plain { root, key } => super::State::Plain { root, key },
                super::State::Ranges { ranges, .. } | super::State::Ranged { ranges, .. } => {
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
    /// # Safety
    /// page contains at least one admitted range. Its bytes and source remain unchanged.
    pub unsafe fn try_page<'a, N: buffer::raw::Length, E>(
        source: &mut Option<Data<'d>>,
        page: hold::raw::Set<'a, &mut storage::Owned, N>,
    ) -> Result<
        buffer::raw::Input<
            (
                Option<Data<'d>>,
                base::Either<
                    super::Run<'d>,
                    buffer::raw::Input<mem::raw::Owner<ranges::raw::Header<'d>>, &'a [(N, N)]>,
                >,
            ),
            (NonZero<usize>, NonZero<u32>, NonZero<u32>),
        >,
        E,
    >
    where
        E: From<alloc::Error> + From<assembly::Error>,
    {
        let (page, spans, len) = page.into_parts();
        let len = unsafe { NonZero::new_unchecked(len) };
        // SAFETY: this nonempty Set admitted the complete u32 range count.
        let logical = unsafe { NonZero::new_unchecked(spans.len() as u32) };
        let last = unsafe { super::Part::freeze(page, spans, logical) }?;
        let prior: super::Totals<NonZero<u32>> = match source.as_ref() {
            None => {
                // SAFETY: this nonempty Set admitted its positive exact byte sum.
                let proof = (len, logical, NonZero::<u32>::MIN);
                // SAFETY: only the final page contributes to these admitted totals.
                return Ok(unsafe { buffer::raw::Input::from_parts((None, last), proof) });
            }
            Some(source) => match &source.state {
                super::State::Contiguous { owner, .. } => {
                    super::Totals::<NonZero<u32>>::from(owner)
                }
                super::State::Ranges { owner, .. } => super::Totals::from(owner),
                super::State::Plain { root, key } => {
                    unsafe { root.get().totals(&key.occupied()) }.into()
                }
                super::State::Ranged { root, key, .. } => unsafe {
                    root.get().totals(&key.occupied())
                },
            },
        };
        let resident = match &last {
            base::Either::Left(owner) => buffer::Residency::resident(owner),
            base::Either::Right(input) => buffer::Residency::resident(input.source.get().source()),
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
        // SAFETY: this exact source tuple retains the admitted total and range origins.
        Ok(unsafe { buffer::raw::Input::from_parts(source, proof) })
    }
}
