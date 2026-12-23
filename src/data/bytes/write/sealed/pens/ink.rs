use crate::{
    data::bytes::{
        scan,
        write::{self, swap},
    },
    proof::{decimal, width},
};
use std::mem;

/// the front of a door's room is written up to a place, which only an ink can say
pub(in crate::data::bytes::write::sealed) struct Wrote {
    from: usize,
    at: *mut u8,
}

impl Wrote {
    #[inline(always)]
    pub(in crate::data::bytes::write::sealed) fn count(&self) -> usize {
        self.at.addr() - self.from
    }

    /// the place behind the last byte
    #[inline(always)]
    pub(in crate::data::bytes::write::sealed) const fn end(self) -> *mut u8 {
        self.at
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
    from: usize,
    at: *mut u8,
    /// what nobody has counted
    free: usize,
}

impl Place {
    /// the front of what is free behind a door
    #[inline(always)]
    fn of(door: &mut impl Door, free: usize) -> Self {
        let at = door.free().as_mut_ptr().cast::<u8>();
        let from = at.addr();
        Self { from, at, free }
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
        Ok(ink.wrote())
    }

    #[inline(always)]
    fn here(&self) -> *mut u8 {
        self.place.at.wrapping_add(self.skip)
    }

    #[inline(always)]
    fn wrote(&self) -> Wrote {
        Wrote {
            from: self.place.from,
            at: self.here(),
        }
    }

    #[inline(always)]
    fn step(&mut self, count: usize) {
        self.place.at = self.place.at.wrapping_add(count);
    }

    /// takes the constants before into the place, for what goes by an index from here on
    #[inline(always)]
    fn settle(&mut self) {
        self.place.at = self.here();
        self.skip = 0;
    }

    /// lays down a word whose first letter alone was counted, and says how long it is
    #[inline(always)]
    fn word(&mut self, at: usize, (word, count): ([u8; 8], usize)) -> usize {
        self.run(at, 8).write_copy_of_slice(&word);
        self.place.free -= count - 1;
        count
    }

    /// the door goes on with this text
    #[inline(always)]
    fn late<const SET: u128>(&mut self, rest: swap::Spelled<'_, SET>) -> Result<(), D::Error> {
        let free = self.door.late(self.wrote(), rest, self.place.free)?;
        self.place = Place::of(self.door, free);
        Ok(())
    }

    /// goes on with the rest of a text that is not plain, and says where it stands then
    #[cold]
    #[inline(never)]
    fn judged<const SET: u128>(
        mut self,
        rest: &[u8],
        jury: &write::Jury,
        table: &swap::Table<SET>,
    ) -> Result<Place, D::Error> {
        write::Stream::swap(&mut self, swap::Spelled(jury.judge(rest), table))?;
        Ok(self.place)
    }

    /// `len` bytes, `from` behind the text
    #[inline(always)]
    fn run(&mut self, from: usize, len: usize) -> &mut [mem::MaybeUninit<u8>] {
        let place = self.here().wrapping_add(from).cast();
        // SAFETY: the room holds what `Most` counted and `free` more, and each step below keeps to these
        unsafe {
            use std::slice::from_raw_parts_mut;
            from_raw_parts_mut(place, len)
        }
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
        let mut rest = text;
        loop {
            use std::hint::cold_path;
            let stop = 'walk: {
                let Some(last) = rest.len().checked_sub(16) else {
                    let out = self.run(0, rest.len());
                    break 'walk scan::Class::<SET, false>::short(rest, out);
                };
                let mut at = 0;
                while at < last {
                    if let (Some(block), Some(to)) =
                        (rest[at..].first_chunk(), self.run(at, 16).first_chunk_mut())
                    {
                        let mut stops = scan::Class::<SET, false>::pass(block, to);
                        while let Some(stop) = stops.first() {
                            cold_path();
                            let place = at + stop.get();
                            if place >= last || self.place.free < 7 {
                                break 'walk Some(place);
                            }
                            let more = self.word(place, table.word(rest[place])) - 1;
                            self.step(more);
                            let tail = &rest[place + 1..][..16];
                            self.run(place + 1, 16).write_copy_of_slice(tail);
                            stops = stop.skip::<1>();
                        }
                    }
                    at += 16;
                }
                match (rest.last_chunk(), self.run(last, 16).first_chunk_mut()) {
                    (Some(block), Some(to)) => {
                        let stops = scan::Class::<SET, false>::pass(block, to);
                        stops.first().map(|stop| last + stop.get())
                    }
                    _ => None,
                }
            };
            let Some(stop) = stop else {
                self.step(rest.len());
                return Ok(());
            };
            cold_path();
            self.step(stop);
            rest = rest.get(stop..).unwrap_or_default();
            loop {
                let [byte, next @ ..] = rest else {
                    return Ok(());
                };
                let word = table.word(*byte);
                if word.1 == 1 {
                    break;
                }
                if self.place.free < 7 {
                    return self.late(swap::Spelled(rest, table));
                }
                let count = self.word(0, word);
                self.step(count);
                rest = next;
            }
        }
    }

    #[inline(always)]
    fn unread<const SET: u128>(
        &mut self,
        write::Unread { text, jury }: write::Unread<'_>,
        table: &swap::Table<SET>,
    ) -> Result<(), Self::Error> {
        self.settle();
        let bytes = text.bytes();
        match scan::Class::<SET, true>::carry(text, self.run(0, bytes.len() + 16)) {
            Ok(()) => self.step(bytes.len()),
            Err(count) => {
                self.step(count);
                let ink = Ink {
                    place: self.place,
                    skip: self.skip,
                    door: &mut *self.door,
                };
                self.place = ink.judged(&bytes[count..], jury, table)?;
            }
        }
        Ok(())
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
