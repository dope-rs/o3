use std::mem;

use crate::depot::arena::linked::row::sealed::{Cells, Ends, Index, Lane};
use crate::depot::queue::pool::fair::credit::{Book, Shortage};

pub struct Draft<'s, 't, 'd, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> {
    pub(super) lane: Lane<'s, 'd, T, K, L, B, C>,
    pub(super) cells: &'t mut Cells<'d>,
    pub(super) links: Ends,
    pub(super) remaining: [u32; 2],
}

pub struct Spot<'a, D> {
    draft: &'a mut D,
    index: Index,
    resident: u32,
    rest: [u32; 2],
}

impl<'d, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> Draft<'_, '_, 'd, T, K, L, B, C> {
    pub fn index(&self) -> Index {
        self.lane.index()
    }

    pub fn remaining(&self) -> [u32; 2] {
        self.remaining
    }

    pub fn try_entry(&mut self, resident: u32) -> Result<Spot<'_, Self>, Shortage> {
        let [entries, have] = self.remaining;
        let rest = [
            entries.checked_sub(1).ok_or(Shortage::Entries)?,
            have.checked_sub(resident).ok_or(Shortage::Resident {
                requested: resident,
                available: have,
            })?,
        ];
        let index = self
            .lane
            .slab
            .rows
            .free
            .get()
            .ok_or(Shortage::Storage { available: 0 })?;
        Ok(Spot {
            draft: self,
            index,
            resident,
            rest,
        })
    }

    pub fn publish(self) -> Result<(), [u32; 2]> {
        if self.remaining != [0; 2] {
            return Err(self.remaining);
        }
        if let Some(first) = self.links.0.head() {
            let links = self.lane.account().state();
            self.lane
                .slab
                .rows
                .append(self.cells, links, first, self.links.0.back());
        }
        mem::forget(self);
        Ok(())
    }

    fn pop(&mut self, cursor: &mut Option<Index>) -> Option<u32> {
        let index = (*cursor)?;
        let rows = &self.lane.slab.rows;
        let node = rows.cell(self.cells, index);
        let (next, resident) = node.retire();
        unsafe { node.value.assume_init_drop() };
        rows.recycle(node, index);
        *cursor = next;
        Some(resident)
    }
}

impl<'d, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> Spot<'_, Draft<'_, '_, 'd, T, K, L, B, C>> {
    pub fn insert(self, body: T, tag: K, wire: L) {
        let draft = self.draft;
        let rows = &draft.lane.slab.rows;
        let node = rows.take(draft.cells, self.index);
        node.value.write((body, tag));
        node.publish(wire, self.resident);
        rows.append(draft.cells, &draft.links, self.index, Some(self.index));
        draft.remaining = self.rest;
    }
}

impl<'d, T, K: Copy, L: Copy, B: Book<'d, Ends>, C> Drop for Draft<'_, '_, 'd, T, K, L, B, C> {
    fn drop(&mut self) {
        let account = self.lane.account();
        let mut cursor = self.links.0.head();
        let mut next = self.pop(&mut cursor);
        while let Some(previous) = next {
            next = self.pop(&mut cursor);
            account.refund::<false>(self.cells, [1, previous]);
        }
        account.refund::<true>(self.cells, self.remaining);
    }
}
