use crate::{
    data::bytes::{
        scan,
        write::{self, swap},
    },
    proof::{decimal, width},
};
use std::mem;

/// the front of a door's room is written up to a place, which only an ink can say
pub(in crate::data::bytes::write::sealed) struct Wrote(*mut u8);

impl Wrote {
    /// how many bytes they are, in the room that the door has lent
    #[inline(always)]
    pub(in crate::data::bytes::write::sealed) fn count<T>(&self, room: &[T]) -> usize {
        self.0.addr() - room.as_ptr().addr()
    }

    /// the place behind the last byte
    #[inline(always)]
    pub(in crate::data::bytes::write::sealed) const fn end(self) -> *mut u8 {
        self.0
    }
}

/// what an ink writes into, and what gives it more of it
pub(in crate::data::bytes::write::sealed) trait Door {
    type Error;

    fn spare(&self) -> usize;

    /// the `spare` bytes behind the text
    fn free(&mut self) -> &mut [mem::MaybeUninit<u8>];

    /// room for `need` behind the text; says what is free beyond that
    fn more(&mut self, need: usize) -> Result<usize, Self::Error>;

    /// takes what is written and puts the rest of a text behind it, `free` are too few; says what is free then
    fn late<const SET: u128>(
        &mut self,
        wrote: Wrote,
        rest: swap::Spelled<'_, SET>,
        free: usize,
    ) -> Result<usize, Self::Error>;
}

/// where an ink stands in the room that it was lent; its door is not asked while it writes
#[derive(Clone, Copy)]
struct Place {
    at: *mut u8,
    /// what nobody has counted
    free: usize,
}

impl Place {
    /// the front of what is free behind a door
    #[inline(always)]
    fn of(door: &mut impl Door, free: usize) -> Self {
        let at = door.free().as_mut_ptr().cast();
        Self { at, free }
    }

    /// `len` bytes, `from` behind it
    #[inline(always)]
    fn run(&mut self, from: usize, len: usize) -> &mut [mem::MaybeUninit<u8>] {
        let place = self.at.wrapping_add(from).cast();
        // SAFETY: the room holds what `Most` counted and `free` more, and each step below keeps to these
        unsafe {
            use std::slice::from_raw_parts_mut;
            from_raw_parts_mut(place, len)
        }
    }

    #[inline(always)]
    fn step(&mut self, count: usize) {
        self.at = self.at.wrapping_add(count);
    }

    /// lays down a word whose first letter alone was counted, and says how much longer it is
    #[inline(always)]
    fn word(&mut self, at: usize, (word, count): ([u8; 8], usize)) -> usize {
        self.run(at, 8).write_copy_of_slice(&word);
        self.free -= count - 1;
        count - 1
    }

    /// sixteen bytes of a text to their place, and which of them stop
    #[inline(always)]
    fn copy<const SET: u128, const STRICT: bool>(&mut self, text: &[u8], at: usize) -> scan::Stops {
        match (text[at..].first_chunk(), self.run(at, 16).first_chunk_mut()) {
            (Some(block), Some(to)) => scan::Class::<SET, STRICT>::pass(block, to),
            _ => scan::Stops::NONE,
        }
    }

    /// each sixteen looked at once: a letter out of `SET` goes as its word, `STRICT` judges long ones; where it halts
    #[inline(always)]
    fn walk<const SET: u128, const STRICT: bool>(
        &mut self,
        text: &[u8],
        table: &swap::Table<SET>,
    ) -> Option<usize> {
        use std::hint::cold_path;
        let last = text.len().saturating_sub(16);
        let mut at = 0;
        while at < last {
            let mut stops = self.copy::<SET, STRICT>(text, at);
            while let Some(stop) = stops.first() {
                cold_path();
                let place = at + stop.get();
                if STRICT && !text[place].is_ascii() {
                    let Some(left) = stop.alone(&text[place..]) else {
                        return Some(place);
                    };
                    stops = left;
                    continue;
                }
                if place >= last || self.free < 7 {
                    return Some(place);
                }
                let more = self.word(place, table.word(text[place]));
                self.step(more);
                let tail = &text[place + 1..][..16];
                self.run(place + 1, 16).write_copy_of_slice(tail);
                stops = stop.skip::<1>();
            }
            at += 16;
        }
        let mut stops = self.copy::<SET, STRICT>(text, last);
        if STRICT {
            stops = stops.from(at - last);
        }
        while let Some(stop) = stops.first() {
            cold_path();
            let place = last + stop.get();
            match stop.alone(&text[place..]) {
                Some(left) if STRICT => stops = left,
                _ => return Some(place),
            }
        }
        None
    }

    /// stands behind a text, or where it `stop`s; gives what is left of it then
    #[inline(always)]
    fn stand<'t>(&mut self, text: &'t [u8], stop: Option<usize>) -> Option<&'t [u8]> {
        let Some(stop) = stop else {
            self.step(text.len());
            return None;
        };
        self.step(stop);
        Some(text.split_at(stop).1)
    }

    /// a text that is proven; gives what is left when no room is there for a word of it
    #[inline(always)]
    fn swap<'t, const SET: u128>(&mut self, text: &'t [u8], table: &swap::Table<SET>) -> &'t [u8] {
        let stop = if text.len() < 16 {
            scan::Class::<SET, false>::short(text, self.run(0, text.len()))
        } else {
            self.walk::<SET, false>(text, table)
        };
        let Some(rest) = self.stand(text, stop) else {
            return &[];
        };
        let left;
        (*self, left) = self.slow(rest, table);
        left
    }

    /// letter by letter from one that stops on, near the end or where no room is there for a word
    #[cold]
    #[inline(never)]
    fn slow<'t, const SET: u128>(
        mut self,
        rest: &'t [u8],
        table: &swap::Table<SET>,
    ) -> (Self, &'t [u8]) {
        for (at, byte) in rest.iter().enumerate() {
            let word = table.word(*byte);
            if word.1 == 1 {
                self.run(0, 1).write_copy_of_slice(&[*byte]);
                self.step(1);
                continue;
            }
            if self.free < 7 {
                return (self, &rest[at..]);
            }
            let more = self.word(0, word);
            self.step(1 + more);
        }
        (self, &[])
    }

    /// as `swap`, a text that nobody has read: its letters of several bytes stand close, or it is none
    #[cold]
    #[inline(never)]
    fn judged<'t, const SET: u128>(
        mut self,
        rest: &'t [u8],
        jury: &write::Jury,
        table: &swap::Table<SET>,
    ) -> (Self, &'t [u8]) {
        let left = self.swap(jury.judge(rest), table);
        (self, left)
    }
}

/// writes a phrase without a question at each step, for `Most` has counted all of them
pub(in crate::data::bytes::write::sealed) struct Ink<'s, D> {
    place: Place,
    skip: usize,
    door: &'s mut D,
}

impl<'s, D: Door> Ink<'s, D> {
    #[inline(always)]
    pub(in crate::data::bytes::write::sealed) fn write(
        source: &impl write::Phrase,
        door: &'s mut D,
    ) -> Result<Wrote, D::Error> {
        use crate::data::bytes::write::sealed::pens::most::Most;
        let need = Most::of(source).sum();
        let free = match door.spare().checked_sub(need) {
            Some(free) => free,
            None => door.more(need)?,
        };
        let mut ink = Self {
            place: Place::of(door, free),
            skip: 0,
            door,
        };
        source.stream(&mut ink)?;
        ink.settle();
        Ok(Wrote(ink.place.at))
    }

    /// takes the constants before into the place, for what goes by an index from here on
    #[inline(always)]
    fn settle(&mut self) {
        self.place.step(self.skip);
        self.skip = 0;
    }

    /// `len` bytes, `from` behind the text
    #[inline(always)]
    fn run(&mut self, from: usize, len: usize) -> &mut [mem::MaybeUninit<u8>] {
        self.place.run(self.skip + from, len)
    }

    #[inline(always)]
    fn step(&mut self, count: usize) {
        self.place.step(count);
    }

    /// the door goes on with what is `left` of a text, if anything is
    #[inline(always)]
    fn late<const SET: u128>(
        &mut self,
        left: &[u8],
        table: &swap::Table<SET>,
    ) -> Result<(), D::Error> {
        if left.is_empty() {
            return Ok(());
        }
        let rest = swap::Spelled(left, table);
        let free = self
            .door
            .late(Wrote(self.place.at), rest, self.place.free)?;
        self.place = Place::of(self.door, free);
        Ok(())
    }
}

impl<D: Door> write::Stream for Ink<'_, D> {
    type Error = D::Error;

    #[inline(always)]
    fn append(&mut self, source: &[u8]) -> Result<(), Self::Error> {
        self.run(0, source.len()).write_copy_of_slice(source);
        self.step(source.len());
        Ok(())
    }

    #[inline(always)]
    fn number<T: width::Bitwidth>(
        &mut self,
        value: &decimal::Printer<T>,
    ) -> Result<(), Self::Error> {
        let count = if let Some((text, count)) = value.few() {
            self.run(0, 4).write_copy_of_slice(&text);
            count as usize
        } else if let Some((minus, mass)) = value.split() {
            use crate::data::bytes::write::sealed::digits::{slack, wide};
            let limit = decimal::Printer::<T>::LIMIT;
            wide(self.run(0, limit + slack(limit)), minus, mass)
        } else {
            let count = value.width().get();
            value.emit(self.run(0, count));
            count
        };
        self.step(count);
        Ok(())
    }

    #[inline(always)]
    fn prefix(&mut self, text: write::Prefix<'_>) -> Result<(), Self::Error> {
        let (source, len) = text.parts();
        let mut at = 0;
        for block in source.as_chunks::<16>().0 {
            self.run(at, 16).write_copy_of_slice(block);
            at += 16;
            if at >= len {
                break;
            }
        }
        if at < len {
            let rest = text.as_bytes().get(at..).unwrap_or_default();
            self.run(at, rest.len()).write_copy_of_slice(rest);
        }
        self.step(len);
        Ok(())
    }

    #[inline(always)]
    fn block<const N: usize>(
        &mut self,
        write::Block(text, len): write::Block<'_, N>,
    ) -> Result<(), Self::Error> {
        self.run(0, N).write_copy_of_slice(text);
        self.step(len.get());
        Ok(())
    }

    #[inline(always)]
    fn fixed<const N: usize>(&mut self, text: &'static write::Fixed<N>) -> Result<(), Self::Error> {
        let (blocks, len) = text.parts();
        let mut at = 0;
        for block in blocks {
            if at >= len {
                break;
            }
            self.run(at, 16).write_copy_of_slice(block);
            at += 16;
        }
        self.skip += len;
        Ok(())
    }

    #[inline(always)]
    fn lead<const N: usize>(&mut self, lead: &'static write::Lead<N>) -> Result<(), Self::Error> {
        let (blocks, len) = lead.text.parts();
        let mut at = 0;
        for block in blocks {
            self.run(at, 16).write_copy_of_slice(block);
            at += 16;
            if at >= len {
                break;
            }
        }
        self.step(len);
        Ok(())
    }

    #[inline(always)]
    fn swap<const SET: u128>(
        &mut self,
        swap::Spelled(text, table): swap::Spelled<'_, SET>,
    ) -> Result<(), Self::Error> {
        self.settle();
        let left = self.place.swap(text, table);
        self.late(left, table)
    }

    #[inline(always)]
    fn unread<const SET: u128>(
        &mut self,
        write::Unread { text, jury }: write::Unread<'_>,
        table: &swap::Table<SET>,
    ) -> Result<(), Self::Error> {
        self.settle();
        let (text, whole) = text.parts();
        let stop = if text.len() >= 16 {
            self.place.walk::<SET, true>(text, table)
        } else if let (Some(block), Some(to)) =
            (whole.first_chunk(), self.run(0, 16).first_chunk_mut())
        {
            let stops = scan::Class::<SET, true>::pass(block, to);
            if stops.is_behind(text.len()) {
                None
            } else {
                use crate::data::bytes::scan::Stop;
                stops.first().map(Stop::get)
            }
        } else {
            scan::Class::<SET, true>::short(text, self.run(0, text.len()))
        };
        let Some(rest) = self.place.stand(text, stop) else {
            return Ok(());
        };
        let left;
        (self.place, left) = self.place.judged(rest, jury, table);
        self.late(left, table)
    }

    #[inline(always)]
    fn real(&mut self, value: decimal::Real) -> Result<(), Self::Error> {
        use crate::data::bytes::write::sealed::digits::REAL;
        if let Some(place) = self.run(0, REAL).first_chunk_mut() {
            use crate::data::bytes::write::sealed::digits::point;
            let count = point(place, value);
            self.step(count);
        }
        Ok(())
    }

    #[inline(always)]
    fn flag(&mut self, value: bool) -> Result<(), Self::Error> {
        let word = &FLAGS[usize::from(value)];
        self.run(0, 8).write_copy_of_slice(word);
        self.step(usize::from(!value));
        self.skip += SHORT;
        Ok(())
    }
}

const SHORT: usize = write::FLAGS[1].len();

static FLAGS: [[u8; 8]; 2] = {
    assert!(write::FLAGS[0].len() == SHORT + 1);
    let [no, yes] = &write::FLAGS;
    [
        no.parts().0[0].as_chunks().0[0],
        yes.parts().0[0].as_chunks().0[0],
    ]
};
