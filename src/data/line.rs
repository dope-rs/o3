use crate::{
    proof::{outcome, range, width},
    store::layout,
};
use std::{marker, mem, num, ops};

const END: u32 = 0;
const OUT: u32 = u32::MAX;
const OFF: u32 = u32::MAX - 1;
const MOST: usize = OFF as usize - 1;

/// which row it is, for the [`Rows`] that gave it
pub struct Key<T>(num::NonZeroU32, marker::PhantomData<*mut T>);

impl<T> Copy for Key<T> {}
impl<T> Clone for Key<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Eq for Key<T> {}
impl<T> PartialEq for Key<T> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<T> Key<T> {
    const fn new(number: u32) -> Self {
        Self(
            num::NonZeroU32::MIN.saturating_add(number),
            marker::PhantomData,
        )
    }

    fn word(word: u32) -> Option<Self> {
        Some(Self(num::NonZeroU32::new(word)?, marker::PhantomData))
    }

    pub const fn number(self) -> u32 {
        self.0.get() - 1
    }
}

#[derive(Clone, Copy)]
struct Link {
    prior: u32,
    next: u32,
}

impl Link {
    const OUT: Self = Self {
        prior: OUT,
        next: END,
    };
}

struct Row<T, const K: usize> {
    own: T,
    links: [Link; K],
}

impl<T, const K: usize> Row<T, K> {
    const OUT: [Link; K] = {
        assert!(K > 0, "a row that no list can hold");
        [Link::OUT; K]
    };
}

/// rows that hang in up to `K` lanes at once
pub struct Rows<T, const K: usize>(Vec<Row<T, K>>);

impl<T, const K: usize> Rows<T, K> {
    pub const BLANK: Self = Self(Vec::new());

    pub(in crate::data) fn new<W: width::Bitwidth, C: range::Clause>(
        count: range::Fitted<W, C>,
    ) -> Result<Self, layout::Starved> {
        use crate::store::vector::Pile;
        const { assert!(C::HIGH <= MOST as u64) }
        Ok(Self(Pile::reserve(count)?))
    }

    pub fn reserve(&mut self, more: usize) {
        self.0.reserve_exact(more.min(MOST - self.0.len()));
    }

    pub fn room(&mut self) -> Result<Room<'_, T, K>, outcome::Depleted> {
        if self.0.len() == self.0.capacity() {
            self.grow()?;
        }
        Ok(Room {
            rows: self,
            spare: None,
        })
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self) -> Result<(), outcome::Depleted> {
        let len = self.0.len();
        self.reserve(len.max(4));
        if len == self.0.capacity() {
            Err(outcome::Depleted)
        } else {
            Ok(())
        }
    }

    pub fn key(&self, number: u32) -> Option<Key<T>> {
        ((number as usize) < self.0.len()).then(|| Key::new(number))
    }

    /// the row of this number, if it hangs in lane `I`
    pub fn find<const I: usize>(&mut self, number: u32) -> Option<(Key<T>, &mut T)> {
        const { assert!(I < K) }
        let row = self.0.get_mut(number as usize)?;
        (row.links[I].prior < OFF).then_some((Key::new(number), &mut row.own))
    }

    pub fn linked<const I: usize>(&self, at: Key<T>) -> Option<&T> {
        const { assert!(I < K) }
        let row = self.0.get(at.number() as usize)?;
        (row.links[I].prior < OFF).then_some(&row.own)
    }

    pub fn iter(&self) -> impl Iterator<Item = (Key<T>, &T)> {
        let rows = self.0.iter().enumerate();
        rows.map(|(number, row)| (Key::new(number as u32), &row.own))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (Key<T>, &mut T)> {
        let rows = self.0.iter_mut().enumerate();
        rows.map(|(number, row)| (Key::new(number as u32), &mut row.own))
    }

    fn row(&mut self, word: u32) -> Option<&mut Row<T, K>> {
        self.0.get_mut(word.wrapping_sub(1) as usize)
    }

    fn enter<const I: usize>(&mut self, word: u32, link: Link) -> Option<&mut T> {
        const { assert!(I < K) }
        let row = self.row(word)?;
        if row.links[I].prior != OUT {
            return None;
        }
        row.links[I] = link;
        Some(&mut row.own)
    }
}

impl<T, const K: usize> ops::Index<Key<T>> for Rows<T, K> {
    type Output = T;
    fn index(&self, at: Key<T>) -> &T {
        &self.0[at.number() as usize].own
    }
}

impl<T, const K: usize> ops::IndexMut<Key<T>> for Rows<T, K> {
    fn index_mut(&mut self, at: Key<T>) -> &mut T {
        &mut self.0[at.number() as usize].own
    }
}

struct Spare<'r, T> {
    at: Key<T>,
    head: &'r mut u32,
    lane: usize,
}

/// the place for one more row
#[must_use]
pub struct Room<'r, T, const K: usize> {
    rows: &'r mut Rows<T, K>,
    spare: Option<Spare<'r, T>>,
}

impl<T, const K: usize> Room<'_, T, K> {
    pub fn push(self, own: T) -> Key<T> {
        let rows = &mut self.rows.0;
        let Some(Spare { at, head, lane }) = self.spare else {
            let at = Key::new(rows.len() as u32);
            rows.push(Row {
                own,
                links: Row::<T, K>::OUT,
            });
            return at;
        };
        let row = &mut rows[at.number() as usize];
        *head = mem::replace(&mut row.links[lane], Link::OUT).next;
        row.own = own;
        at
    }
}

/// rows one behind the other, in lane `I`
pub struct Line<T, const I: usize> {
    head: u32,
    tail: u32,
    count: u32,
    _rows: marker::PhantomData<*mut T>,
}

/// goes through a line and lends one row after the other
pub struct Walk<'r, T, const I: usize, const K: usize> {
    rows: &'r mut Rows<T, K>,
    next: u32,
}

impl<T, const I: usize, const K: usize> Walk<'_, T, I, K> {
    pub fn step(&mut self) -> Option<(Key<T>, &mut T)> {
        const { assert!(I < K) }
        let at = Key::word(self.next)?;
        let row = self.rows.row(self.next)?;
        self.next = row.links[I].next;
        Some((at, &mut row.own))
    }
}

impl<T, const I: usize> Line<T, I> {
    pub const BLANK: Self = Self {
        head: END,
        tail: END,
        count: 0,
        _rows: marker::PhantomData,
    };

    pub const fn len(&self) -> u32 {
        self.count
    }

    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn front(&self) -> Option<Key<T>> {
        Key::word(self.head)
    }

    pub fn back(&self) -> Option<Key<T>> {
        Key::word(self.tail)
    }

    pub fn iter<'r, const K: usize>(
        &self,
        rows: &'r Rows<T, K>,
    ) -> impl Iterator<Item = (Key<T>, &'r T)> {
        const { assert!(I < K) }
        use std::iter::from_fn;
        let mut next = self.front();
        from_fn(move || {
            let at = next?;
            let row = rows.0.get(at.number() as usize)?;
            next = Key::word(row.links[I].next);
            Some((at, &row.own))
        })
    }

    pub const fn walk<'r, const K: usize>(&self, rows: &'r mut Rows<T, K>) -> Walk<'r, T, I, K> {
        Walk {
            rows,
            next: self.head,
        }
    }

    const fn last(&self) -> Link {
        Link {
            prior: self.tail,
            next: END,
        }
    }

    fn close<'r, const K: usize>(
        &mut self,
        rows: &'r mut Rows<T, K>,
        word: u32,
    ) -> Option<&'r mut T> {
        match rows.row(self.tail) {
            Some(row) => row.links[I].next = word,
            None => self.head = word,
        }
        self.tail = word;
        self.count += 1;
        Some(&mut rows.row(word)?.own)
    }

    pub fn push_back<'r, const K: usize>(
        &mut self,
        rows: &'r mut Rows<T, K>,
        at: Key<T>,
    ) -> Option<&'r mut T> {
        let word = at.0.get();
        rows.enter::<I>(word, self.last())?;
        self.close(rows, word)
    }

    pub fn push_front<'r, const K: usize>(
        &mut self,
        rows: &'r mut Rows<T, K>,
        at: Key<T>,
    ) -> Option<&'r mut T> {
        let word = at.0.get();
        let link = Link {
            prior: END,
            next: self.head,
        };
        rows.enter::<I>(word, link)?;
        match rows.row(self.head) {
            Some(row) => row.links[I].prior = word,
            None => self.tail = word,
        }
        self.head = word;
        self.count += 1;
        Some(&mut rows.row(word)?.own)
    }

    fn part<'r, const K: usize>(
        &mut self,
        rows: &'r mut Rows<T, K>,
        at: Key<T>,
        rest: Link,
    ) -> Option<&'r mut T> {
        const { assert!(I < K) }
        let word = at.0.get();
        let link = &mut rows.row(word)?.links[I];
        if link.prior >= OFF {
            return None;
        }
        let Link { prior, next } = mem::replace(link, rest);
        match rows.row(prior) {
            Some(row) => row.links[I].next = next,
            None => self.head = next,
        }
        match rows.row(next) {
            Some(row) => row.links[I].prior = prior,
            None => self.tail = prior,
        }
        self.count -= 1;
        Some(&mut rows.row(word)?.own)
    }

    pub fn remove<'r, const K: usize>(
        &mut self,
        rows: &'r mut Rows<T, K>,
        at: Key<T>,
    ) -> Option<&'r mut T> {
        self.part(rows, at, Link::OUT)
    }

    /// moves a row of another line to the back of this one
    pub fn take<'r, const K: usize>(
        &mut self,
        line: &mut Self,
        rows: &'r mut Rows<T, K>,
        at: Key<T>,
    ) -> Option<&'r mut T> {
        line.part(rows, at, self.last())?;
        self.close(rows, at.0.get())
    }

    /// moves a row of this line to its back
    pub fn renew<'r, const K: usize>(
        &mut self,
        rows: &'r mut Rows<T, K>,
        at: Key<T>,
    ) -> Option<&'r mut T> {
        let word = at.0.get();
        if word == self.tail {
            return Some(&mut rows.row(word)?.own);
        }
        self.part(rows, at, self.last())?;
        self.close(rows, word)
    }

    pub fn pop_front<'r, const K: usize>(
        &mut self,
        rows: &'r mut Rows<T, K>,
    ) -> Option<(Key<T>, &'r mut T)> {
        let at = self.front()?;
        Some((at, self.remove(rows, at)?))
    }
}

/// rows that nobody uses, in lane `I`
pub struct Stack<T, const I: usize> {
    head: u32,
    _rows: marker::PhantomData<*mut T>,
}

impl<T, const I: usize> Stack<T, I> {
    pub const BLANK: Self = Self {
        head: END,
        _rows: marker::PhantomData,
    };

    pub fn room<'r, const K: usize>(
        &'r mut self,
        rows: &'r mut Rows<T, K>,
    ) -> Result<Room<'r, T, K>, outcome::Depleted> {
        const { assert!(I < K) }
        let Some(at) = Key::word(self.head) else {
            return rows.room();
        };
        let (head, lane) = (&mut self.head, I);
        let spare = Some(Spare { at, head, lane });
        Ok(Room { rows, spare })
    }

    pub fn push<'r, const K: usize>(
        &mut self,
        rows: &'r mut Rows<T, K>,
        at: Key<T>,
    ) -> Option<&'r mut T> {
        let word = at.0.get();
        let link = Link {
            prior: OFF,
            next: self.head,
        };
        let own = rows.enter::<I>(word, link)?;
        self.head = word;
        Some(own)
    }

    pub fn take<'r, const K: usize>(
        &mut self,
        line: &mut Line<T, I>,
        rows: &'r mut Rows<T, K>,
        at: Key<T>,
    ) -> Option<&'r mut T> {
        let link = Link {
            prior: OFF,
            next: self.head,
        };
        let own = line.part(rows, at, link)?;
        self.head = at.0.get();
        Some(own)
    }

    pub fn pop<'r, const K: usize>(
        &mut self,
        rows: &'r mut Rows<T, K>,
    ) -> Option<(Key<T>, &'r mut T)> {
        const { assert!(I < K) }
        let at = Key::word(self.head)?;
        let row = rows.row(self.head)?;
        self.head = mem::replace(&mut row.links[I], Link::OUT).next;
        Some((at, &mut row.own))
    }
}

const _: () = {
    assert!(size_of::<Option<Key<u64>>>() == 4);
    assert!(size_of::<Line<u64, 0>>() == 12 && size_of::<Stack<u64, 0>>() == 4);
    assert!(size_of::<Rows<u64, 1>>() == size_of::<Vec<u64>>());
};
