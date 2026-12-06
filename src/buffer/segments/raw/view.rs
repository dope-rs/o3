use crate::{
    buffer::{self, segments::ranges, storage},
    depot::arena::linked,
    mem::rc,
};
use std::ops;

pub struct View<'a, 'd, R: Copy = ()> {
    span: Span<'a, 'd, R>,
}

enum Span<'a, 'd, R: Copy> {
    Contiguous {
        owner: &'a super::Run<'d>,
        bytes: ops::Range<usize>,
    },
    Ranges {
        owner: &'a ranges::raw::Owned<'d>,
        index: u32,
        start: u32,
        end: u32,
        ranges: R,
    },
}

impl<'d, R: Copy> View<'_, 'd, R> {
    pub fn len(&self) -> usize {
        match &self.span {
            Span::Contiguous { bytes, .. } => bytes.end - bytes.start,
            Span::Ranges { start, end, .. } => (*end - *start) as usize,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn project(mut self, range: ops::Range<usize>) -> Option<Self> {
        if range.start > range.end || range.end > self.len() {
            return None;
        }
        match &mut self.span {
            Span::Contiguous { bytes, .. } => {
                bytes.end = bytes.start + range.end;
                bytes.start += range.start;
            }
            Span::Ranges { start, end, .. } => {
                *end = *start + range.end as u32;
                *start += range.start as u32;
            }
        }
        Some(self)
    }

    pub fn try_project(self) -> Result<Option<super::Part<'d, R>>, rc::Error> {
        Ok(Some(match self.span {
            Span::Contiguous { owner, bytes } => {
                if bytes.is_empty() {
                    return Ok(None);
                }
                let bytes = unsafe { owner.as_ref().get_unchecked(bytes) };
                let owner = buffer::View {
                    source: owner.as_inner(),
                    proof: bytes,
                }
                .try_clone()?;
                super::Part::Contiguous(unsafe { storage::raw::present(owner) })
            }
            Span::Ranges {
                owner,
                index,
                start,
                end,
                ranges,
            } => {
                if start == end {
                    return Ok(None);
                }
                super::Part::Ranges(
                    unsafe { owner.try_project(index, start as usize..end as usize) }?,
                    ranges,
                )
            }
        }))
    }
}

impl<R: Copy> AsRef<[u8]> for View<'_, '_, R> {
    fn as_ref(&self) -> &[u8] {
        match &self.span {
            Span::Contiguous { owner, bytes } => unsafe {
                owner.as_ref().get_unchecked(bytes.clone())
            },
            Span::Ranges {
                owner, start, end, ..
            } => unsafe {
                owner
                    .source()
                    .as_ref()
                    .get_unchecked(*start as usize..*end as usize)
            },
        }
    }
}

impl<'a, 'd, R: Copy> View<'a, 'd, R> {
    pub fn new<I: Copy>(source: &'a mut super::Data<'d, I, R>, mut index: usize) -> Option<Self> {
        let span = match &source.state {
            super::State::Contiguous { owner, .. } => {
                if index != 0 {
                    return None;
                }
                Span::Contiguous {
                    owner,
                    bytes: 0..owner.len().get(),
                }
            }
            super::State::Ranges { owner, ranges } => {
                if index >= owner.count().get() as usize {
                    return None;
                }
                let index = owner.first + index as u32;
                let (start, end) = unsafe { owner.span(index) };
                Span::Ranges {
                    owner,
                    index,
                    start,
                    end,
                    ranges: *ranges,
                }
            }
            super::State::Plain { root, key } => {
                let mut nodes = unsafe {
                    linked::Iter::new(&root.get().nodes, key.occupied().head(root.get()))
                };
                loop {
                    let owner = nodes.next()?;
                    if index == 0 {
                        break Span::Contiguous {
                            owner,
                            bytes: 0..owner.len().get(),
                        };
                    }
                    index -= 1;
                }
            }
            super::State::Ranged { root, key, ranges } => {
                let mut nodes = unsafe {
                    linked::Iter::new(&root.get().nodes, key.occupied().head(root.get()))
                };
                loop {
                    let part = nodes.next()?;
                    let count = part.count().get() as usize;
                    if index < count {
                        break match part {
                            super::Part::Contiguous(owner) => Span::Contiguous {
                                owner,
                                bytes: 0..owner.len().get(),
                            },
                            super::Part::Ranges(owner, _) => {
                                let index = owner.first + index as u32;
                                let (start, end) = unsafe { owner.span(index) };
                                Span::Ranges {
                                    owner,
                                    index,
                                    start,
                                    end,
                                    ranges: *ranges,
                                }
                            }
                        };
                    }
                    index -= count;
                }
            }
        };
        Some(Self { span })
    }
}
