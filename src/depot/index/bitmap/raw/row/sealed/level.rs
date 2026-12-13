use std::num::NonZero;

use crate::depot::index::bitmap;

/// One nonempty source position admitted before a row retains it.
pub(super) struct Position<S>(pub(super) S, pub(super) usize);

impl<S> Position<S> {
    pub(super) fn row<W: bitmap::Width>(self) -> bitmap::raw::Row<S, (), (), W>
    where
        S: bitmap::raw::Words<W>,
    {
        bitmap::raw::Row::new(
            self.0,
            (),
            NonZero::<u32>::MIN.saturating_add(self.1 as u32),
        )
    }
}

pub(super) struct Level<'a, W: bitmap::Width> {
    pub(super) words: &'a [bitmap::Word<W>],
    pub(super) bits: usize,
}

impl<W: bitmap::Width> Position<Level<'_, W>> {
    pub(super) fn pop(mut self) -> Option<NonZero<u32>> {
        let found = self.find::<true>();
        if found.is_some() || self.1 == 0 {
            return found;
        }
        self.1 = 0;
        self.find::<true>()
    }

    pub(super) fn find<const POP: bool>(&self) -> Option<NonZero<u32>> {
        let level = &self.0;
        let mut start = self.1;
        let radix = W::BITS as usize;
        let mut last = level.bits - 1;
        let mut offset = 0;
        let mut shift = 0;
        loop {
            let mut index = start / radix;
            // SAFETY: the checked position belongs to this exact level; each
            // preceding level contributes exactly its word count to offset.
            let mut word = unsafe { level.words.get_unchecked(offset + index) };
            let mut current = word.value.get();
            let mut bits = (current & (!W::ZERO << (start % radix))).offset();
            if bits != 0 {
                loop {
                    index = index * radix + bits.trailing_zeros() as usize;
                    if shift == 0 {
                        if POP {
                            Leaf(level, index, word, current).write::<false>();
                        }
                        return Some(NonZero::<u32>::MIN.saturating_add(index as u32));
                    }
                    offset -= ((level.bits - 1) >> shift) + 1;
                    shift -= W::BITS.trailing_zeros();
                    // SAFETY: offset subtracts this preceding level's exact length;
                    // the set summary bit proves this exact child is nonempty.
                    word = unsafe { level.words.get_unchecked(offset + index) };
                    current = word.value.get();
                    bits = current.offset();
                }
            }
            last >>= W::BITS.trailing_zeros();
            if index == last {
                return None;
            }
            offset += last + 1;
            start = index + 1;
            shift += W::BITS.trailing_zeros();
        }
    }
}

pub(super) struct Leaf<'a, W: bitmap::Width>(
    pub(super) &'a Level<'a, W>,
    pub(super) usize,
    pub(super) &'a bitmap::Word<W>,
    pub(super) W,
);

impl<W: bitmap::Width> Leaf<'_, W> {
    pub(super) fn write<const SET: bool>(self) {
        let Self(level, mut index, mut word, mut current) = self;
        let radix = W::BITS as usize;
        let mut last = (level.bits - 1) / radix;
        let mut offset = 0;
        loop {
            let mask = !(!W::ZERO << 1) << (index % radix);
            let next = if SET { current | mask } else { current & !mask };
            word.value.set(next);
            let crossing = if SET { W::ZERO } else { mask };
            if current != crossing || last == 0 {
                return;
            }
            offset += last + 1;
            last >>= W::BITS.trailing_zeros();
            index /= radix;
            // SAFETY: the exact summary hierarchy contains this parent word;
            // prior propagation changed only its child, not the parent itself.
            word = unsafe { level.words.get_unchecked(offset + index / radix) };
            current = word.value.get();
        }
    }
}
