use std::{num::NonZero, ops::ControlFlow};

use crate::{
    base::Either,
    buffer::{
        hold::Charge,
        segments::{
            self,
            scatter::lanes::{Member, Spans, Trim},
        },
    },
    depot::{self, arena::linked, queue::pool},
    mem::slot,
};

type Occupied<'a, 'd> = slot::Occupied<'a, Member<'d>>;

pub(in crate::buffer::segments::scatter) struct Anchor {
    index: linked::raw::Index,
    start: u64,
    position: super::Position,
}

impl Anchor {
    pub(in crate::buffer::segments::scatter) fn seek<'a, 'd>(
        lane: pool::Lane<'a, Member<'d>, Option<Self>>,
        offset: u64,
    ) -> Option<Spans<'a, 'd>> {
        let (saved, store, links) = lane.split();
        let (index, start, position) = match saved {
            Some(anchor) if anchor.start <= offset => (anchor.index, anchor.start, anchor.position),
            _ => (links.head_raw(), 0, super::Position::new()),
        };
        // SAFETY: only a hit in this lane installs the index. Removal clears
        // it before refund, and the split keeps this exact partition borrowed.
        let rest = unsafe { linked::Iter::new(store, index) };
        Self::find::<true>(rest, offset, start, position, saved)
    }

    pub(in crate::buffer::segments::scatter) fn replay<'a, 'd>(
        view: pool::View<'a, Member<'d>, Option<Self>>,
        offset: u64,
    ) -> Option<Spans<'a, 'd>> {
        Self::find::<false>(view.iter(), offset, 0, super::Position::new(), &mut None)
    }

    fn find<'a, 'd, const SAVE: bool>(
        mut rest: linked::Iter<'a, Member<'d>>,
        offset: u64,
        mut start: u64,
        mut position: super::Position,
        saved: &mut Option<Self>,
    ) -> Option<Spans<'a, 'd>> {
        loop {
            let (index, member) = rest.next_entry()?;
            let skip = usize::try_from(offset - start).unwrap_or(usize::MAX);
            let result = match member.view() {
                Either::Left(data) => {
                    // SAFETY: only the initial saved member can retain a checkpoint.
                    // Each later member starts fresh and selection checks the offset.
                    unsafe { segments::raw::Cursor::select(data, &mut position, skip) }
                        .map(Either::Left)
                        .map_err(|len| len.get())
                }
                Either::Right(bytes) => match bytes.get(skip..) {
                    Some(suffix) if !suffix.is_empty() => Ok(Either::Right(suffix)),
                    _ => Err(bytes.len()),
                },
            };
            match result {
                Ok(first) => {
                    if SAVE {
                        *saved = Some(Self {
                            index,
                            start,
                            position,
                        });
                    }
                    return Some(Spans {
                        first: Some(first),
                        rest,
                    });
                }
                Err(len) => {
                    start += len as u64;
                    position = super::Position::new();
                }
            }
        }
    }

    fn len(member: &Member<'_>) -> usize {
        match member.view() {
            Either::Left(data) => data.len().get(),
            Either::Right(bytes) => bytes.len(),
        }
    }

    fn removed(saved: &mut Option<Self>, len: usize) {
        if let Some(anchor) = saved {
            if anchor.start < len as u64 {
                *saved = None;
            } else {
                anchor.start -= len as u64;
            }
        }
    }

    pub(in crate::buffer::segments::scatter) fn pop<'a, 'd>(
        mut head: pool::Front<'a, Member<'d>, Option<Self>>,
    ) -> Occupied<'a, 'd> {
        let (member, saved) = head.parts_mut();
        if saved.is_some() {
            Self::removed(saved, Self::len(member));
        }
        head.into_payload()
    }

    pub(in crate::buffer::segments::scatter) fn retire<'a, 'd, const N: usize>(
        mut head: pool::Front<'a, Member<'d>, Option<Self>>,
        front: usize,
        ack: NonZero<usize>,
    ) -> Result<ControlFlow<(Occupied<'a, 'd>, usize), Trim<N>>, depot::Bounds> {
        const { assert!(N <= 1) };
        let (member, saved) = head.parts_mut();
        let len = Self::len(member);
        let free = len.checked_sub(front).ok_or(depot::Bounds {
            index: front,
            capacity: len,
        })?;
        if let Some(left) = ack.get().checked_sub(free) {
            Self::removed(saved, len);
            return Ok(ControlFlow::Break((head.into_payload(), left)));
        }
        let through = front + ack.get();
        let mut trim = Trim {
            front: through,
            resident: 0,
            segments: 0,
            proof: [Charge::default(); N],
        };
        if let Member::Retained(data) = member {
            // SAFETY: ack < len - front proves a strict prefix. Fresh zero
            // targets cannot exceed this single owner's original admission.
            (trim.resident, trim.segments) = unsafe {
                segments::raw::Data::pop_prefix(data, &mut trim.front, trim.proof.each_mut())
            };
            if let Some(anchor) = saved
                && let Some(removed) = NonZero::new(through - trim.front)
            {
                if anchor.start != 0 {
                    anchor.start -= removed.get() as u64;
                } else if data.contiguous().is_some() {
                    anchor.position = super::Position::new();
                } else {
                    anchor.position.rebase(removed);
                }
            }
        }
        Ok(ControlFlow::Continue(trim))
    }
}
