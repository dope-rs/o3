use std::{
    mem::{self, MaybeUninit},
    num::NonZero,
    ptr::NonNull,
    slice,
};

use crate::{
    alloc::tail,
    depot::{
        heap::{
            self,
            packed::{Counts, HIDDEN, Header, Layout, NONE, Pending, State, Store},
        },
        map::{
            Entry,
            keyed::{
                self, HasSlot, inline,
                spool::{Seek, Tie},
            },
        },
        queue::links::Index,
    },
};

enum Word {
    Next,
    Owner,
    Inverse,
    Member,
    Previous,
    Following,
    Head,
    Tail,
    Linked,
}

type Block<H, K> = tail::raw::Block<Header<H, K>, MaybeUninit<u8>>;
type Seats<K> = [MaybeUninit<Option<Tie<K>>>];
type Directory<'a, K> = keyed::Cells<&'a mut [Option<Tie<K>>]>;

pub struct Rows<'a, H = ()> {
    head: &'a mut State<H>,
    bytes: NonNull<u8>,
}

pub struct Vacant<'a, K, H = ()> {
    rows: Rows<'a, H>,
    slot: Entry<u32, inline::Gap<'a, Tie<K>, Seek<K>>>,
    counts: Counts,
}

fn parts<H, K>(block: &mut Block<H, K>) -> (Rows<'_, H>, &mut Seats<K>) {
    let (header, tail) = block.parts_mut();
    let head = &mut header.inner;
    let count = head.layout.seats.get();
    let base = NonNull::from(tail).cast::<MaybeUninit<Option<Tie<K>>>>();
    unsafe {
        let bytes = base.add(count).cast();
        let seats = slice::from_raw_parts_mut(base.as_ptr(), count);
        (Rows { head, bytes }, seats)
    }
}

pub(in crate::depot::heap::packed) fn rows<H, K>(block: &mut Block<H, K>) -> Rows<'_, H> {
    parts(block).0
}

pub(in crate::depot::heap::packed) fn initialize<K: Copy, H>(store: &mut Store<K, H>) {
    let (rows, seats) = parts(&mut store.bytes);
    for seat in seats {
        seat.write(None);
    }
    let planes = rows.planes();
    let capacity = planes.layout.capacity;
    for index in 0..capacity {
        let next = if index + 1 == capacity {
            NONE
        } else {
            index + 1
        };
        unsafe {
            planes.word(Word::Next, index).write_unaligned(next);
            planes.word(Word::Inverse, index).write_unaligned(NONE);
            planes.word(Word::Head, index).write_unaligned(next);
        }
    }
}

fn split<H, K>(block: &mut Block<H, K>) -> (Rows<'_, H>, Directory<'_, K>) {
    let (rows, seats) = parts(block);
    (rows, unsafe {
        keyed::raw::Adopt::adopt(seats.assume_init_mut())
    })
}

#[derive(Clone, Copy)]
struct Planes<'a> {
    layout: &'a Layout,
    bytes: NonNull<u8>,
}

impl<H> Rows<'_, H> {
    fn planes(&self) -> Planes<'_> {
        Planes {
            layout: &self.head.layout,
            bytes: self.bytes,
        }
    }
}

impl Planes<'_> {
    fn at<T>(&self, offset: u32, index: u32) -> *mut T {
        self.bytes
            .as_ptr()
            .wrapping_add(offset as usize)
            .cast::<T>()
            .wrapping_add(index as usize)
    }

    fn word(&self, field: Word, index: u32) -> *mut u32 {
        self.at(self.layout.words[field as usize], index)
    }

    fn wide(&self, field: usize, index: u32) -> *mut u64 {
        self.at(self.layout.wide[field], index)
    }

    unsafe fn read(&self, field: Word, index: u32) -> u32 {
        unsafe { self.word(field, index).read_unaligned() }
    }

    unsafe fn value(&self, field: usize, index: u32) -> u64 {
        unsafe { self.wide(field, index).read_unaligned() }
    }

    unsafe fn place(&self, spot: u32, index: u32) {
        unsafe {
            self.word(Word::Member, spot).write_unaligned(index);
            self.word(Word::Inverse, index).write_unaligned(spot);
        }
    }
}

pub(in crate::depot::heap::packed) fn minimum<H, K>(block: &Block<H, K>) -> Option<u64> {
    let view = tail::raw::View::new(block);
    let head = &view.header().inner;
    if head.len == 0 {
        return None;
    }
    let layout = &head.layout;
    let base = NonNull::from(view.as_slice()).cast::<Option<Tie<K>>>();
    unsafe {
        let bytes = base.add(layout.seats.get()).cast();
        let planes = Planes { layout, bytes };
        Some(planes.value(1, planes.read(Word::Member, 0)))
    }
}

pub(in crate::depot::heap::packed) fn deferred<H, K>(
    block: &mut Block<H, K>,
    index: u32,
    id: u64,
) -> Option<Pending<'_>> {
    let rows = rows(block);
    let planes = rows.planes();
    if index >= planes.layout.capacity {
        return None;
    }
    unsafe {
        let spot = planes.read(Word::Inverse, index);
        if spot >= rows.head.len || planes.read(Word::Member, spot) != index {
            return None;
        }
        let tag = planes.word(Word::Owner, index);
        let owner = tag.read_unaligned();
        if owner & HIDDEN == 0 || planes.value(2, owner & !HIDDEN) != id {
            return None;
        }
        Some(Pending(&mut *tag.cast()))
    }
}

struct Dense<'a> {
    planes: Planes<'a>,
    len: u32,
}

impl heap::raw::Source for Dense<'_> {
    type Rank<'a>
        = u64
    where
        Self: 'a;

    fn len(&self) -> u32 {
        self.len
    }

    unsafe fn rank(&self, spot: u32) -> u64 {
        unsafe { self.planes.value(1, self.planes.read(Word::Member, spot)) }
    }

    unsafe fn shift(&self, from: u32, to: u32) {
        unsafe { self.planes.place(to, self.planes.read(Word::Member, from)) }
    }
}

pub(in crate::depot::heap::packed) fn vacant<H, K: keyed::Cell + Copy + Eq>(
    block: &mut Block<H, K>,
    key: K,
) -> Option<Vacant<'_, K, H>> {
    let (rows, seats) = split(block);
    if rows.head.len == rows.head.layout.capacity {
        return None;
    }
    let (slot, linked) = match seats.into_entry(Seek(key)) {
        Entry::Vacant(gap) => (Entry::Vacant(gap), 0),
        Entry::Occupied(seat) => {
            let owner = seat.get().slot().get() - 1;
            let count = unsafe { rows.planes().read(Word::Linked, owner) };
            (Entry::Occupied(owner), count)
        }
    };
    let counts = match NonZero::new(linked) {
        Some(count) => Counts::Linked(count),
        None => Counts::Idle(rows.head.queues.active),
    };
    Some(Vacant { rows, slot, counts })
}

fn width(a: u64, b: u64) -> usize {
    (u64::BITS - (a ^ b).leading_zeros()) as usize
}

pub(in crate::depot::heap::packed) struct Queues {
    spare: u32,
    active: u32,
    heads: [u32; u64::BITS as usize + 1],
}

impl Queues {
    pub(in crate::depot::heap::packed) fn new(spare: u32) -> Self {
        Self {
            spare,
            active: 0,
            heads: [NONE; u64::BITS as usize + 1],
        }
    }

    unsafe fn push(&mut self, planes: Planes<'_>, index: u32, bucket: usize) {
        let next = mem::replace(&mut self.heads[bucket], index);
        unsafe {
            planes
                .word(Word::Previous, index)
                .write_unaligned(NONE - 1 - bucket as u32);
            planes.word(Word::Following, index).write_unaligned(next);
            if next != NONE {
                planes.word(Word::Previous, next).write_unaligned(index);
            }
        }
    }

    unsafe fn debit(&mut self, planes: Planes<'_>, owner: u32) {
        let count = planes.word(Word::Linked, owner);
        let left = unsafe { count.read_unaligned() } - 1;
        unsafe { count.write_unaligned(left) };
        if left == 0 {
            self.active -= 1;
        }
    }

    unsafe fn unlink(&mut self, planes: Planes<'_>, index: u32, owner: u32) {
        unsafe {
            let previous = planes.read(Word::Previous, index);
            if previous == NONE {
                return;
            }
            let next = planes.read(Word::Following, index);
            match self.heads.get_mut((NONE - 1 - previous) as usize) {
                Some(head) => *head = next,
                None => planes.word(Word::Following, previous).write_unaligned(next),
            }
            if next != NONE {
                planes.word(Word::Previous, next).write_unaligned(previous);
            }
            self.debit(planes, owner);
        }
    }
}

impl<K: keyed::Cell + Copy + Eq + Into<u64>, H> Vacant<'_, K, H> {
    pub fn counts(&self) -> Counts {
        self.counts
    }

    pub fn insert<const VISIBLE: bool>(
        self,
        minimum: u64,
        required: NonZero<u64>,
        pivot: Option<u64>,
    ) -> u32 {
        use heap::raw::Source;

        let required = required.get();
        let Vacant { rows, slot, counts } = self;
        let head = rows.head;
        let planes = Planes {
            layout: &head.layout,
            bytes: rows.bytes,
        };
        let queues = &mut head.queues;
        let index = head.free;
        unsafe {
            let owner = match slot {
                Entry::Vacant(gap) => {
                    let id = gap.key().0.into();
                    let owner = queues.spare;
                    let first = planes.word(Word::Head, owner);
                    queues.spare = first.read_unaligned();
                    first.write_unaligned(index);
                    planes.wide(2, owner).write_unaligned(id);
                    gap.insert(Index::new_raw(owner).position());
                    owner
                }
                Entry::Occupied(owner) => {
                    let tail = planes.read(Word::Tail, owner);
                    planes.word(Word::Next, tail).write_unaligned(index);
                    owner
                }
            };
            let bucket = match pivot {
                Some(base) if required > base => Some(width(base, required)),
                _ => None,
            };
            let count = match (counts, bucket.is_some()) {
                (Counts::Linked(n), linked) => n.get() + u32::from(linked),
                (Counts::Idle(active), true) => {
                    queues.active = active + 1;
                    1
                }
                (Counts::Idle(_), false) => 0,
            };
            planes.word(Word::Tail, owner).write_unaligned(index);
            planes.word(Word::Linked, owner).write_unaligned(count);
            let link = planes.word(Word::Next, index);
            head.free = link.read_unaligned();
            link.write_unaligned(NONE);
            let tag = if VISIBLE { owner } else { owner | HIDDEN };
            planes.word(Word::Owner, index).write_unaligned(tag);
            planes.wide(0, index).write_unaligned(required);
            planes.wide(1, index).write_unaligned(minimum);
            if let Some(bucket) = bucket {
                queues.push(planes, index, bucket);
            } else {
                planes.word(Word::Previous, index).write_unaligned(NONE);
            }
            let dense = Dense {
                planes,
                len: head.len,
            };
            planes.place(dense.rise(head.len, minimum), index);
            head.len += 1;
        }
        index
    }
}

pub(in crate::depot::heap::packed) fn withdraw<const ALL: bool, K: keyed::Cell + Copy + Eq, H>(
    block: &mut Block<H, K>,
    key: K,
) -> Option<(u64, Rows<'_, H>)> {
    use heap::raw::Source;

    let (rows, seats) = split(block);
    let Entry::Occupied(seat) = seats.into_entry(Seek(key)) else {
        return None;
    };
    let owner = seat.get().slot().get() - 1;
    let planes = Planes {
        layout: &rows.head.layout,
        bytes: rows.bytes,
    };
    let first = planes.word(Word::Head, owner);
    unsafe {
        let mut index = first.read_unaligned();
        if !ALL && planes.read(Word::Owner, index) & HIDDEN != 0 {
            return None;
        }
        let required = planes.value(0, index);
        loop {
            let next = planes.read(Word::Next, index);
            rows.head.queues.unlink(planes, index, owner);
            let spot = planes.read(Word::Inverse, index);
            rows.head.len -= 1;
            let end = rows.head.len;
            if spot != end {
                let last = planes.read(Word::Member, end);
                let dense = Dense { planes, len: end };
                let at = dense.settle(spot, planes.value(1, last));
                planes.place(at, last);
            }
            planes
                .word(Word::Next, index)
                .write_unaligned(rows.head.free);
            rows.head.free = index;
            if next == NONE {
                seat.clear();
                first.write_unaligned(rows.head.queues.spare);
                rows.head.queues.spare = owner;
                break;
            }
            if !ALL {
                first.write_unaligned(next);
                break;
            }
            index = next;
        }
        Some((required, rows))
    }
}

impl<H> Rows<'_, H> {
    pub fn advance(self, from: u64, to: u64) {
        let queues = &mut self.head.queues;
        if queues.active == 0 || from == to {
            return;
        }
        let planes = Planes {
            layout: &self.head.layout,
            bytes: self.bytes,
        };
        for bucket in 1..=width(from, to) {
            let mut index = mem::replace(&mut queues.heads[bucket], NONE);
            while index != NONE {
                unsafe {
                    let next = planes.read(Word::Following, index);
                    let required = planes.value(0, index);
                    if required > to {
                        queues.push(planes, index, width(to, required));
                    } else {
                        planes.word(Word::Previous, index).write_unaligned(NONE);
                        queues.debit(planes, planes.read(Word::Owner, index) & !HIDDEN);
                    }
                    index = next;
                }
            }
        }
    }
}
