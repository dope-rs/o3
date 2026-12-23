use crate::{
    proof::{outcome, range},
    store::layout,
};
use std::{cell, num};

type Key<const N: usize> = range::Fitted<num::NonZeroU32, range::Degree<N>>;

/// a set of the numbers up to `N` in `W` words, taken in a round
///
/// ```
/// use o3::{data::set::Grove, proof::range::Fitted};
///
/// let set = Grove::<100, { Grove::<100, 0>::WORDS }>::new()?;
/// let [two, nine] = [Fitted::fixed::<2>(), Fitted::fixed::<9>()];
/// set.insert(two);
/// set.insert(nine);
/// assert!(set.take() == Ok(two));
/// set.insert(two);
/// assert!(set.take() == Ok(nine) && set.take() == Ok(two));
/// # Ok::<(), o3::store::layout::Starved>(())
/// ```
pub struct Grove<const N: usize, const W: usize> {
    words: Box<[cell::Cell<u64>; W]>,
    from: cell::Cell<u32>,
}

const _: () = assert!(size_of::<Grove<65536, { Grove::<65536, 0>::WORDS }>>() == 16);

impl<const N: usize> Grove<N, 0> {
    /// how many words a set of the numbers up to `N` has
    pub const WORDS: usize = Shape::new(N).words;
}

#[derive(Clone, Copy)]
struct Tier {
    first: usize,
    last: usize,
}

struct Shape {
    tiers: [Tier; 6],
    height: usize,
    words: usize,
}

impl Shape {
    const fn new(rows: usize) -> Self {
        assert!(rows > 0 && rows <= u32::MAX as usize);
        let mut shape = Self {
            tiers: [Tier { first: 0, last: 0 }; 6],
            height: 0,
            words: 0,
        };
        let mut last = rows - 1;
        loop {
            last >>= 6;
            shape.tiers[shape.height] = Tier {
                first: shape.words,
                last,
            };
            shape.words += last + 1;
            shape.height += 1;
            if last == 0 {
                return shape;
            }
        }
    }
}

/// a bit of one tier: of a key or over it, not behind the last word, or under a bit that is set
#[derive(Clone, Copy)]
struct Spot<const N: usize> {
    depth: usize,
    at: usize,
}

impl<const N: usize> Spot<N> {
    const SHAPE: Shape = Shape::new(N);

    fn of(key: Key<N>) -> Self {
        let (depth, at) = (0, key.prior().get());
        Self { depth, at }
    }

    /// this bit of the lowest tier and those over it
    fn over(self) -> impl Iterator<Item = Self> {
        (0..Self::SHAPE.height).map(move |depth| Self {
            depth,
            at: self.at >> (6 * depth),
        })
    }

    fn seek(depth: usize, at: usize) -> Option<Self> {
        let is_there = depth < Self::SHAPE.height && at >> 6 <= Self::SHAPE.tiers[depth].last;
        is_there.then_some(Self { depth, at })
    }

    /// the word under this bit, which is set: `insert` sets one only over a word that holds one
    const fn under(self) -> Option<(Self, Word<N>)> {
        let Some(depth) = self.depth.checked_sub(1) else {
            return None;
        };
        let at = self.at << 6;
        let word = Word(Self::SHAPE.tiers[depth].first + self.at);
        Some((Self { depth, at }, word))
    }

    const fn word(self) -> Word<N> {
        Word(Self::SHAPE.tiers[self.depth].first + (self.at >> 6))
    }

    const fn bit(self) -> u64 {
        1 << (self.at & 63)
    }
}

/// the place of a word among those of all tiers, told by a `Spot` alone
#[derive(Clone, Copy)]
struct Word<const N: usize>(usize);

struct Tree<'a, const N: usize>(&'a [cell::Cell<u64>]);

impl<const N: usize> Tree<'_, N> {
    fn word(&self, Word(at): Word<N>) -> &cell::Cell<u64> {
        // SAFETY: a `Word` lies in its tier, and `new` made all words of all tiers
        unsafe { self.0.get_unchecked(at) }
    }

    const fn is_empty(&self) -> bool {
        let [.., top] = self.0 else { return true };
        top.get() == 0
    }

    /// the first bit from this one on that is set, in its own word
    fn seen(&self, from: Spot<N>) -> Option<Spot<N>> {
        let rest = self.word(from.word()).get() >> (from.at & 63);
        if rest == 0 {
            return None;
        }
        let at = from.at + rest.trailing_zeros() as usize;
        Some(Spot { at, ..from })
    }

    /// the first bit behind the word of this one that is set, in no word behind `end` but in a round
    fn far<const ROUND: bool>(&self, from: Spot<N>, mut end: u32) -> Option<Spot<N>> {
        let mut spot = from;
        let mut found = loop {
            if !ROUND && (spot.at | 63) + 1 >= end as usize {
                return None;
            }
            end = end.div_ceil(64);
            spot = Spot::seek(spot.depth + 1, (spot.at >> 6) + 1)?;
            if let Some(found) = self.seen(spot) {
                break found;
            }
        };
        while let Some((under, word)) = found.under() {
            found = under;
            found.at |= self.word(word).get().trailing_zeros() as usize;
        }
        Some(found)
    }

    /// the first member from this place on
    fn next<const ROUND: bool>(&self, from: Spot<N>, end: u32) -> Option<Key<N>> {
        let found = match self.seen(from) {
            Some(found) => found,
            None => self.far::<ROUND>(from, end)?,
        };
        let number = found.at as u32 + 1;
        // SAFETY: a set bit is the bit of a key, `insert` sets no other
        Some(unsafe { range::Fitted::assume(num::NonZeroU32::new_unchecked(number)) })
    }

    fn out(&self, key: Key<N>) {
        for spot in Spot::of(key).over() {
            let word = self.word(spot.word());
            word.set(word.get() & !spot.bit());
            if word.get() != 0 {
                break;
            }
        }
    }
}

impl<const N: usize, const W: usize> Grove<N, W> {
    pub fn new() -> Result<Self, layout::Starved> {
        use crate::store::vector::Pile;
        const { assert!(W == Grove::<N, 0>::WORDS, "not the words of this set") }
        Ok(Self {
            words: Pile::zeroed()?,
            from: cell::Cell::new(0),
        })
    }

    const fn tree(&self) -> Tree<'_, N> {
        Tree(self.words.as_slice())
    }

    /// puts a number in, or leaves it there
    pub fn insert(&self, key: Key<N>) {
        let tree = self.tree();
        for spot in Spot::of(key).over() {
            let word = tree.word(spot.word());
            let old = word.get();
            word.set(old | spot.bit());
            if old != 0 {
                break;
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tree().is_empty()
    }

    pub fn take(&self) -> Result<Key<N>, outcome::Dry> {
        let tree = self.tree();
        if tree.is_empty() {
            return Err(outcome::Dry);
        }
        let low = Spot { depth: 0, at: 0 };
        let next = Spot::seek(0, self.from.get() as usize).unwrap_or(low);
        let key = match tree.next::<true>(next, 0) {
            Some(key) => key,
            None => tree.next::<true>(low, 0).ok_or(outcome::Dry)?,
        };
        tree.out(key);
        self.from.set(key.get().get());
        Ok(key)
    }

    /// takes this one out
    pub fn remove(&self, key: Key<N>) -> Result<(), outcome::Dry> {
        let (tree, spot) = (self.tree(), Spot::of(key));
        if tree.word(spot.word()).get() & spot.bit() == 0 {
            return Err(outcome::Dry);
        }
        tree.out(key);
        Ok(())
    }

    /// the lowest member from `from` to `to`, it stays
    pub fn first(&self, from: Key<N>, to: Key<N>) -> Result<Key<N>, outcome::Dry> {
        let end = to.get().get();
        match self.tree().next::<false>(Spot::of(from), end) {
            Some(key) if key.get().get() <= end => Ok(key),
            _ => Err(outcome::Dry),
        }
    }

    /// takes out the lowest member from `from` to `to`
    pub fn within(&self, from: Key<N>, to: Key<N>) -> Result<Key<N>, outcome::Dry> {
        let key = self.first(from, to)?;
        self.tree().out(key);
        Ok(key)
    }
}
