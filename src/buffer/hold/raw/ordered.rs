use std::{collections::TryReserveError, ops::Range};

use crate::{
    base::marker::ThreadBound,
    buffer::{self, hold::ranges},
    mem::Rejected,
};

#[derive(Debug, Default)]
pub struct Ordered {
    runs: Vec<(u32, u32)>,
    bytes: u32,
    _thread: ThreadBound,
}

impl Ordered {
    pub fn clear(&mut self) {
        self.runs.clear();
        self.bytes = 0;
    }

    pub fn try_reserve(&mut self, extra: usize) -> Result<(), TryReserveError> {
        self.runs.try_reserve_exact(extra)
    }

    pub const fn count(&self) -> usize {
        self.runs.len()
    }

    pub const fn bytes(&self) -> usize {
        self.bytes as usize
    }

    pub fn try_push(
        &mut self,
        Range { start, end }: Range<usize>,
    ) -> Result<(), super::OrderError> {
        let error = super::OrderError::Range { start, end };
        if start >= end || end > u32::MAX as usize {
            return Err(error);
        }
        let start = start as u32;
        let end = end as u32;
        if let Some(last) = self.runs.last_mut()
            && last.1 >= start
        {
            if last.1 != start {
                return Err(error);
            }
            last.1 = end;
        } else {
            self.runs
                .try_reserve(1)
                .map_err(super::OrderError::Reserve)?;
            self.runs.push((start, end));
        }
        self.bytes += end - start;
        Ok(())
    }

    pub fn try_set<S: buffer::raw::Source>(
        &self,
        source: S,
    ) -> Result<super::Set<'_, S>, Rejected<S, ranges::Error>> {
        if let Some(&(start, end)) = self.runs.last() {
            let len = source.as_ref().len();
            if end as usize > len {
                return Err(Rejected::new(
                    source,
                    ranges::Error::Bounds {
                        index: (self.count() - 1) as u32,
                        start,
                        end,
                        len,
                    },
                ));
            }
        }
        Ok(super::Set::admitted(source, &self.runs, self.bytes()))
    }
}
