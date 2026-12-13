use crate::{
    buffer::{self, hold::Charge, segments},
    depot::{arena::linked, capacity},
    mem::{self, slot},
};
use std::{convert::Infallible, mem::replace, num::NonZero};

mod prefix;
pub(in crate::buffer::segments::raw) use prefix::{Boundary, Prefix, Selection};

pub struct Cut<'a, 'd, const N: usize> {
    source: &'a mut super::Data<'d, (), Infallible>,
    charge: [Charge; N],
    detail: Detail<'a, 'd>,
}

enum Detail<'a, 'd> {
    Contiguous(NonZero<usize>),
    Plain(Selection<'a, 'd>),
}

impl<const N: usize> Cut<'_, '_, N> {
    pub fn charges(&self) -> [Charge; N] {
        self.charge
    }

    pub fn resident(&self) -> usize {
        if const { N == 1 } {
            return self.charge[0].resident;
        }
        match &self.detail {
            Detail::Contiguous(_) => {
                let super::State::Contiguous { owner, .. } = &self.source.state else {
                    unreachable!("state")
                };
                buffer::Residency::resident(owner)
            }
            Detail::Plain(selected) => selected.prefix.total.resident,
        }
    }

    pub fn split(&self) -> [Charge; N] {
        let mut output = [Charge::default(); N];
        if N == 1 {
            let resident = match &self.detail {
                Detail::Contiguous(_) => self.charge[0].resident,
                Detail::Plain(selected) => selected.prefix.edge_mem,
            };
            for item in &mut output {
                *item = Charge::from_split(resident);
            }
        }
        output
    }

    pub fn released(&self) -> [Charge; N] {
        let mut output = self.charge;
        for (charge, split) in output.iter_mut().zip(self.split()) {
            charge.resident -= split.resident;
            charge.owners -= split.owners;
        }
        output
    }
}

impl<'d, const N: usize> AsRef<super::Data<'d, (), Infallible>> for Cut<'_, 'd, N> {
    fn as_ref(&self) -> &super::Data<'d, (), Infallible> {
        self.source
    }
}

impl<'a, 'd, const N: usize> Cut<'a, 'd, N> {
    fn demote(
        source: &mut super::Data<'d, (), Infallible>,
        owner: super::Run<'d>,
    ) -> mem::raw::Owner<super::Plain<'d>> {
        let state = super::State::Contiguous { owner, inline: () };
        let super::State::Plain(held) = replace(&mut source.state, state) else {
            unreachable!("state")
        };
        held.into_parts().0
    }

    pub fn write<'p, B>(
        self,
        out: slot::Vacant<'p, super::Data<'d, (), Infallible>, B>,
    ) -> Result<slot::Occupied<'p, super::Data<'d, (), Infallible>, B>, segments::Error> {
        let Self {
            source,
            detail,
            charge: _,
        } = self;
        let state = match detail {
            Detail::Contiguous(amount) => {
                let boundary = Boundary::contiguous(super::Proper { source, amount });
                let owner = boundary.retain()?.take();
                super::State::Contiguous { owner, inline: () }
            }
            Detail::Plain(selected) => 'plain: {
                let super::State::Plain(super::Held { root, key }) = &mut source.state else {
                    unreachable!("state")
                };

                let input = &**root;
                let cut = selected
                    .boundary
                    .map(prefix::Boundary::retain)
                    .transpose()?;
                if selected.prefix.total.nodes.get() == 1 {
                    let rest = selected.prefix.rest;
                    let next = selected.prefix.next;
                    let owner = unsafe { selected.prefix.single(input, key, cut) };
                    if rest.get() == 1 {
                        let tail = super::Claim(&input.nodes, next).take();
                        drop(Self::demote(source, tail));
                    }
                    break 'plain super::State::Contiguous { owner, inline: () };
                }
                if selected.prefix.rest.get() == 1 {
                    let split = cut.map(prefix::Split::take);
                    let (rest, vacancy) = super::Claim(&input.nodes, selected.prefix.next)
                        .live()
                        .take();
                    let split = match split {
                        Some(owner) => Some(vacancy.insert(owner)),
                        None => {
                            drop(vacancy);
                            None
                        }
                    };
                    let row =
                        super::Row::Held(super::Claim(&input.rows, selected.prefix.row).live());
                    let key = unsafe { selected.prefix.publish(input, split, row) };
                    let root = Self::demote(source, rest);
                    break 'plain super::State::Plain(super::Held { root, key });
                }
                let root = input.try_hold().map_err(segments::Error::Retain)?;
                input.admit(capacity::Count::new(u32::from(cut.is_some())), true)?;
                let split = match cut {
                    Some(split) => {
                        let slot = unsafe { linked::raw::Vacant::reserve(&input.nodes) };
                        Some(slot.insert(split.take()))
                    }
                    None => None,
                };
                let key = unsafe { selected.prefix.partition(input, key, split) };
                super::State::Plain(super::Held { root, key })
            }
        };
        Ok(out.insert(super::Data { state }))
    }
}

impl<const N: usize> Cut<'_, '_, N> {
    pub fn discard(self) {
        let Self {
            source,
            detail,
            charge: _,
        } = self;
        match detail {
            Detail::Contiguous(amount) => {
                let boundary = Boundary::contiguous(super::Proper { source, amount });
                unsafe { boundary.discard() }
            }
            Detail::Plain(selected) => {
                let super::State::Plain(super::Held { root, key }) = &mut source.state else {
                    unreachable!("state")
                };
                let rest = selected.prefix.rest;
                let next = selected.prefix.next;
                let input = &**root;
                let detached = unsafe { selected.discard(input, key) };
                let tail = if rest.get() == 1 {
                    Some(super::Claim(&input.nodes, next).take())
                } else {
                    None
                };
                if let Some(detached) = detached {
                    drop(detached.drain());
                }
                if let Some(owner) = tail {
                    drop(Self::demote(source, owner));
                }
            }
        }
    }
}

impl<'a, 'd, const N: usize> Cut<'a, 'd, N> {
    pub(in crate::buffer::segments::raw) unsafe fn new(
        proper: super::Proper<&'a mut super::Data<'d, (), Infallible>>,
    ) -> Self {
        let super::Proper { source, amount } = proper;
        let mut charge = [Charge::default(); N];
        let detail = match &mut source.state {
            super::State::Contiguous { owner, .. } => {
                if N == 1 {
                    charge.fill(Charge::from_owner(
                        amount.get(),
                        buffer::Residency::resident(owner),
                    ));
                }
                Detail::Contiguous(amount)
            }
            super::State::Plain(held) => {
                let (selected, value) = unsafe {
                    Selection::new::<N>(super::Proper {
                        source: super::Bound::from(&*held),
                        amount,
                    })
                };
                charge = value;
                Detail::Plain(selected)
            }
            super::State::Ranges { ranges, .. } | super::State::Ranged(_, ranges) => {
                match *ranges {}
            }
        };
        Cut {
            source,
            charge,
            detail,
        }
    }
}
