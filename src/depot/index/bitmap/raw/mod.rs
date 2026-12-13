use std::{
    alloc::Layout,
    marker::PhantomData,
    mem,
    num::NonZero,
    ops::{self, ControlFlow},
    ptr, slice,
};

use crate::{
    alloc::{self, Overflow},
    base::marker::ThreadBound,
    depot::{
        self, Bounds,
        index::bitmap::{Access as _, Fill, Shape, Word},
    },
};

mod row;
pub use row::Row;
mod words;
pub use words::Words;

trait Reference: ops::Deref {}

impl<S> Reference for &S {}
impl<S> Reference for &mut S {}

/// A completed removal retaining its original bounded row and source plane.
pub struct Removed;

type Position = NonZero<u16>;
type Link = Option<Position>;

#[repr(C)]
struct Record<K, V> {
    key: Option<K>,
    next: Link,
    value: V,
}

#[repr(C)]
pub struct Table<K, V> {
    map: ptr::NonNull<Link>,
    offset: usize,
    shape: Shape,
    bytes: u32,
    slots: u16,
    free: Link,
    owner: PhantomData<(K, V, ThreadBound)>,
}

pub struct Build<K, V>(Table<K, V>);
pub struct Place<K, V>(Table<K, V>);

pub struct Vacant<'a, K, V> {
    table: &'a mut Table<K, V>,
    id: u16,
}

pub struct Grant<'a, K, V> {
    table: &'a mut Table<K, V>,
    id: u16,
    position: Position,
}

pub struct Occupied<'a, K, V> {
    table: &'a mut Table<K, V>,
    id: u16,
    position: Position,
}

struct View<'a, K, V>(&'a Table<K, V>);

unsafe impl<K, V> Words for View<'_, K, V> {
    type Plane = ();
    type Size = u32;

    fn shape(&self) -> Shape {
        self.0.shape
    }

    fn words(&self, (): ()) -> &[Word] {
        let bytes = self.0.shape.bits() * mem::size_of::<Link>();
        let offset = alloc::raw::Layout::<Word>::offset(bytes);
        let base = self.0.map.as_ptr().wrapping_byte_add(offset);
        unsafe { slice::from_raw_parts(base.cast(), self.0.shape.words()) }
    }
}

impl<K: Copy, V> Build<K, V> {
    pub fn try_new(logical: usize, physical: u32) -> Result<Self, alloc::Error> {
        if logical > usize::from(u16::MAX) + 1 || physical > u32::from(u16::MAX) {
            return Err(alloc::Error::Overflow);
        }
        let shape = Shape::<u32>::new(logical as u32);
        let map = alloc::raw::Layout::<Link>::try_layout(logical)?;
        let (layout, words) = alloc::raw::Layout::<Word>::try_extend(map, shape.words())?;
        let (layout, offset) =
            alloc::raw::Layout::<Record<K, V>>::try_extend(layout, physical as usize)?;
        let layout = layout.pad_to_align();
        let bytes = u32::try_from(layout.size()).map_err(|_size| Overflow)?;
        let table = Table {
            map: alloc::raw::Layout::<Link>::try_allocate(layout)?,
            offset,
            shape,
            bytes,
            slots: 0,
            free: Position::new(physical as u16),
            owner: PhantomData,
        };
        let start = table.map.as_ptr().wrapping_byte_add(words).cast::<Word>();
        unsafe {
            table.map.as_ptr().write_bytes(0, logical);
            for (index, value) in shape.fill(Fill::Full).enumerate() {
                start.add(index).write(value);
            }
        }
        if let Ok(zero) = Row::try_new(View(&table), 0) {
            zero.update::<false>(());
        }
        Ok(Self(table))
    }

    pub fn next(self) -> ControlFlow<Table<K, V>, Place<K, V>> {
        if Position::new(self.0.slots) == self.0.free {
            ControlFlow::Break(self.0)
        } else {
            ControlFlow::Continue(Place(self.0))
        }
    }
}

impl<K, V> Place<K, V> {
    pub fn position(&self) -> Position {
        Position::MIN.saturating_add(self.0.slots)
    }

    pub fn insert(mut self, value: V) -> Build<K, V> {
        let index = self.0.slots;
        unsafe {
            self.0.records().add(usize::from(index)).write(Record {
                key: None,
                next: Position::new(index),
                value,
            });
        }
        self.0.slots = self.position().get();
        Build(self.0)
    }
}

impl<K, V> Table<K, V> {
    pub const fn slots(&self) -> u16 {
        self.slots
    }

    pub fn capacity(&self) -> usize {
        self.shape.bits()
    }

    fn records(&self) -> *mut Record<K, V> {
        self.map.as_ptr().wrapping_byte_add(self.offset).cast()
    }

    fn record(&self, position: Position) -> &Record<K, V> {
        unsafe { &*self.records().add(usize::from(position.get() - 1)) }
    }

    fn record_mut(&mut self, position: Position) -> &mut Record<K, V> {
        unsafe { &mut *self.records().add(usize::from(position.get() - 1)) }
    }

    fn indexed(&self, id: u16) -> Link {
        let map = unsafe { slice::from_raw_parts(self.map.as_ptr(), self.capacity()) };
        *map.get(usize::from(id))?
    }

    fn update<const FREE: bool>(&mut self, id: u16, link: Link) {
        let position = NonZero::<u32>::MIN.saturating_add(u32::from(id));
        unsafe {
            self.map.as_ptr().add(usize::from(id)).write(link);
            Row::from_source(depot::raw::Proof::physical(View(self), position)).update::<FREE>(());
        }
    }

    pub fn vacant(&mut self, id: u16) -> Result<Option<Vacant<'_, K, V>>, Bounds> {
        let row = Row::try_new(View(self), usize::from(id))?;
        Ok(row.contains(()).then_some(Vacant { table: self, id }))
    }

    pub fn first(&mut self) -> Option<Vacant<'_, K, V>> {
        let id = View(self).find((), 0)?.index() as u16;
        Some(Vacant { table: self, id })
    }

    pub fn mapped(&mut self, id: u16) -> Option<Occupied<'_, K, V>> {
        let position = self.indexed(id)?;
        Some(Occupied {
            table: self,
            id,
            position,
        })
    }
}

impl<K: Copy, V> Table<K, V> {
    pub fn key(&self, id: u16) -> Option<K> {
        self.record(self.indexed(id)?).key
    }

    pub fn at(&self, position: Position) -> Option<(K, &V)> {
        if position.get() > self.slots {
            return None;
        }
        let row = self.record(position);
        Some((row.key?, &row.value))
    }

    pub fn at_mut(&mut self, position: Position) -> Option<(K, &mut V)> {
        if position.get() > self.slots {
            return None;
        }
        let row = self.record_mut(position);
        Some((row.key?, &mut row.value))
    }
}

impl<'a, K, V> Vacant<'a, K, V> {
    pub const fn id(&self) -> u16 {
        self.id
    }

    pub fn place(self) -> Option<Grant<'a, K, V>> {
        Some(Grant {
            position: self.table.free?,
            table: self.table,
            id: self.id,
        })
    }
}

impl<K, V> Grant<'_, K, V> {
    pub const fn position(&self) -> Position {
        self.position
    }

    pub fn insert(self, key: K) {
        let row = self.table.record_mut(self.position);
        row.key = Some(key);
        self.table.free = row.next.take();
        self.table.update::<false>(self.id, Some(self.position));
    }
}

impl<'a, K: Copy, V> Occupied<'a, K, V> {
    pub fn key(&self) -> Option<K> {
        self.table.record(self.position).key
    }

    pub fn get_mut(&mut self) -> &mut V {
        &mut self.table.record_mut(self.position).value
    }

    pub fn parts(self) -> (Position, &'a mut V) {
        (
            self.position,
            &mut self.table.record_mut(self.position).value,
        )
    }

    pub fn vacate(self) {
        let next = self.table.free.replace(self.position);
        let row = self.table.record_mut(self.position);
        row.key = None;
        row.next = next;
        self.table.update::<true>(self.id, None);
    }
}

impl<K, V> Drop for Table<K, V> {
    fn drop(&mut self) {
        let align = mem::align_of::<Link>()
            .max(mem::align_of::<Word>())
            .max(mem::align_of::<Record<K, V>>());
        unsafe {
            let layout = Layout::from_size_align_unchecked(self.bytes as usize, align);
            ptr::drop_in_place(ptr::slice_from_raw_parts_mut(
                self.records(),
                usize::from(self.slots),
            ));
            alloc::raw::Layout::deallocate(layout, self.map);
        }
    }
}

const _: () = {
    assert!(mem::size_of::<Table<(), ()>>() == 4 * mem::size_of::<usize>());
    assert!(mem::size_of::<Vacant<'_, (), ()>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Grant<'_, (), ()>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Occupied<'_, (), ()>>() == 2 * mem::size_of::<usize>());
};
