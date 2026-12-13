use std::{
    alloc::Layout,
    cell::{self, UnsafeCell},
    marker::PhantomData,
    mem::{self, ManuallyDrop, MaybeUninit},
    ptr::{self, NonNull},
};

use crate::{
    alloc::{self, array::Plan},
    base::cell::region,
    depot::arena::{
        flight::sealed::{
            Brand, Directory, Entry, LEASED, Live, Port, Preparation, Slots, Wire, backing::Key,
            builder::Builder,
        },
        linked::chain::{self, List},
    },
};

#[repr(C)]
pub(super) struct Cell<T: Copy, B, const I: u32, const G: u32> {
    pub(super) native: Entry<T, I, G>,
    pub(super) backing: UnsafeCell<MaybeUninit<B>>,
}

#[repr(C, align(8))]
pub(super) struct Group<T: Copy, const I: u32, const G: u32> {
    pub(super) free: cell::Cell<*mut Entry<T, I, G>>,
    pub(super) admission: cell::Cell<u64>,
    next: Option<ManuallyDrop<Allocation<T, I, G>>>,
    layout: Layout,
    pub(super) extent: usize,
}

pub(super) struct Allocation<T: Copy, const I: u32, const G: u32>(NonNull<Group<T, I, G>>);

#[derive(Clone, Copy)]
pub(super) struct GroupRef<'a, T: Copy, const I: u32, const G: u32>(
    NonNull<Group<T, I, G>>,
    PhantomData<&'a Allocation<T, I, G>>,
);

pub struct Store<T: Copy, const I: u32, const G: u32> {
    groups: List<Allocation<T, I, G>>,
    directory: UnsafeCell<Directory<T, I, G>>,
}

pub struct Drain<'d, P, T: Copy, const I: u32, const G: u32> {
    pub(super) arena: &'d Store<T, I, G>,
    pub(super) owner: Brand<'d, P, T>,
}

unsafe impl<T: Copy, const I: u32, const G: u32> chain::raw::Blocks for Allocation<T, I, G> {
    type View<'a>
        = GroupRef<'a, T, I, G>
    where
        Self: 'a;

    fn view(&self) -> Self::View<'_> {
        GroupRef(self.0, PhantomData)
    }

    fn successor<'a>(view: Self::View<'a>) -> Option<&'a Self>
    where
        Self: 'a,
    {
        view.header().next.as_deref()
    }

    fn link(&mut self) -> &mut Option<ManuallyDrop<Self>> {
        unsafe { &mut (*self.0.as_ptr()).next }
    }
}

impl<T: Copy, const I: u32, const G: u32> Group<T, I, G> {
    fn admission(capacity: usize) -> u64 {
        LEASED
            | if capacity == 0 {
                1 << 62
            } else {
                capacity as u64
            }
    }

    fn layout<B>(extent: usize) -> Result<Layout, alloc::Overflow> {
        const { assert!(align_of::<Cell<T, B, I, G>>() >= align_of::<Self>()) };
        let (layout, _) =
            alloc::raw::Layout::<Cell<T, B, I, G>>::try_extend(Layout::new::<Self>(), extent)?;
        Ok(layout)
    }

    unsafe fn first<B>(base: NonNull<Self>) -> NonNull<Cell<T, B, I, G>> {
        let offset = alloc::raw::Layout::<Cell<T, B, I, G>>::offset(size_of::<Self>());
        unsafe { base.byte_add(offset).cast() }
    }

    pub(super) unsafe fn cells<B>(base: NonNull<Self>) -> (NonNull<Cell<T, B, I, G>>, usize) {
        unsafe { (Self::first::<B>(base), base.as_ref().extent) }
    }

    pub(super) unsafe fn entries<B>(
        base: NonNull<Self>,
    ) -> impl DoubleEndedIterator<Item = NonNull<Entry<T, I, G>>> {
        let (first, extent) = unsafe { Self::cells::<B>(base) };
        (0..extent).map(move |index| unsafe { first.add(index).cast() })
    }
}

impl<'a, T: Copy, const I: u32, const G: u32> GroupRef<'a, T, I, G> {
    fn header(self) -> &'a Group<T, I, G> {
        unsafe { self.0.as_ref() }
    }

    fn slots<P>(self) -> Slots<'a, P, T, I, G> {
        Slots {
            group: self.0,
            owner: PhantomData,
        }
    }
}

impl<T: Copy, const I: u32, const G: u32> Allocation<T, I, G> {
    fn try_new<B>(
        end: &mut usize,
        capacity: usize,
        rest: Option<usize>,
    ) -> Result<Self, alloc::Error> {
        let room = Wire::<T, I, G>::LIMIT - *end;
        if capacity > room {
            return Err(alloc::Error::Overflow);
        }
        let extent = match rest {
            Some(tail) if size_of::<B>() == 0 && capacity != 0 => capacity
                .checked_next_power_of_two()
                .filter(|&n| n <= room.saturating_sub(tail))
                .unwrap_or(capacity),
            _ => capacity,
        };
        let layout = Group::<T, I, G>::layout::<B>(extent)?;
        let base = alloc::raw::Layout::<Group<T, I, G>>::try_allocate(layout)?;
        unsafe {
            let first = Group::first::<B>(base).as_ptr();
            let mut next = ptr::null_mut();
            for index in (0..extent).rev() {
                let entry = first.add(index).cast::<Entry<T, I, G>>();
                entry.write(Entry::new((*end + index) as u32, next));
                next = entry;
            }
            let free = if capacity == 0 {
                ptr::null_mut()
            } else {
                first.add(extent - capacity).cast()
            };
            base.as_ptr().write(Group {
                free: cell::Cell::new(free),
                admission: cell::Cell::new(Group::<T, I, G>::admission(capacity)),
                next: None,
                layout,
                extent,
            });
        }
        *end += extent;
        Ok(Self(base))
    }
}

impl<T: Copy, const I: u32, const G: u32> Drop for Allocation<T, I, G> {
    fn drop(&mut self) {
        unsafe { alloc::raw::Layout::deallocate(self.0.as_ref().layout, self.0) }
    }
}

impl<T: Copy, const I: u32, const G: u32> Default for Store<T, I, G> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy, const I: u32, const G: u32> Store<T, I, G> {
    pub const fn new() -> Self {
        Self {
            groups: List::new(),
            directory: UnsafeCell::new(Vec::new()),
        }
    }

    pub fn begin<'d, P, R, F>(
        &'d mut self,
        _: region::Token<region::Identity<'d, 0, P>>,
    ) -> (Builder<'d, P, T, I, G>, Port<'d, P, T, I, G, R, F>)
    where
        T: 'd,
    {
        *self = Self::new();
        let builder = Builder {
            arena: self,
            owner: PhantomData,
        };
        (builder, Port::new())
    }

    fn directory(&self) -> &Directory<T, I, G> {
        unsafe { &*self.directory.get() }
    }

    pub(super) fn len(&self) -> usize {
        self.directory().len()
    }

    pub(super) fn try_plan(
        &self,
        required: usize,
    ) -> Result<Option<Directory<T, I, G>>, alloc::Error> {
        let current = self.directory();
        if required <= current.capacity() {
            return Ok(None);
        }
        let mut next = Plan::try_reserve(current.capacity(), required)?.try_vec()?;
        unsafe {
            ptr::copy_nonoverlapping(current.as_ptr(), next.as_mut_ptr(), current.len());
            next.set_len(current.len());
        }
        Ok(Some(next))
    }

    pub(super) fn finish(&self) {
        for &entry in self.directory() {
            unsafe { Entry::finish(entry) };
        }
    }

    pub(super) fn bind<'d, P>(&'d self, wire: Wire<T, I, G>) -> Option<Live<'d, P, T, I, G>> {
        let entry = *self.directory().get(wire.index() as usize)?;
        unsafe { Entry::bind(entry, wire) }
    }

    pub(super) fn prepare<'d, P, B>(
        &'d self,
        end: &mut usize,
        capacity: usize,
        rest: Option<usize>,
    ) -> Result<Preparation<'d, P, T, I, G>, alloc::Error> {
        if let Some(slots) = self.select::<P, B>(capacity) {
            return Ok(Preparation::Reuse(slots));
        }
        let owned = Allocation::try_new::<B>(end, capacity, rest)?;
        Ok(Preparation::New(owned))
    }

    fn select<P, B>(&self, capacity: usize) -> Option<Slots<'_, P, T, I, G>> {
        let mut selected = None;
        let mut best = usize::MAX;
        'groups: for view in self.groups.iter() {
            let group = view.header();
            if group.extent < capacity
                || group.admission.get() & LEASED != 0
                || Group::<T, I, G>::layout::<B>(group.extent).ok() != Some(group.layout)
            {
                continue;
            }
            let mut count = 0;
            for entry in unsafe { Group::entries::<B>(view.0) } {
                let native = unsafe { entry.as_ref() };
                if native.is_free() {
                    count += 1;
                    if count >= best {
                        continue 'groups;
                    }
                } else if !native.is_retired() {
                    continue 'groups;
                }
            }
            if count >= capacity {
                selected = Some(view);
                best = count;
                if count == capacity {
                    break;
                }
            }
        }
        let view = selected?;
        let group = view.header();
        group.admission.set(Group::<T, I, G>::admission(capacity));
        group.free.set(ptr::null_mut());
        let entries = unsafe { Group::entries::<B>(view.0) };
        for entry in entries
            .rev()
            .filter(|entry| unsafe { entry.as_ref() }.is_free())
            .take(capacity)
        {
            unsafe { Entry::return_free(entry, group) };
        }
        Some(view.slots())
    }

    fn publish<P, B>(
        &self,
        dir: &mut Directory<T, I, G>,
        owned: Allocation<T, I, G>,
    ) -> Slots<'_, P, T, I, G> {
        let view = self.groups.push(owned);
        let start = dir.len();
        unsafe {
            let suffix = dir.as_mut_ptr().add(start);
            for (index, entry) in Group::entries::<B>(view.0).enumerate() {
                suffix.add(index).write(entry);
            }
            dir.set_len(start + view.header().extent);
        }
        view.slots()
    }

    pub(super) fn commit<'d, P, const N: usize, B: 'd>(
        &'d self,
        states: [Preparation<'d, P, T, I, G>; N],
        mut growth: Option<Directory<T, I, G>>,
        _: PhantomData<&mut B>,
    ) -> [Slots<'d, P, T, I, G>; N] {
        let dir = unsafe { &mut *self.directory.get() };
        if let Some(next) = &mut growth {
            mem::swap(dir, next);
        }
        let mut index = 0;
        states.map(|state| {
            index += 1;
            match state {
                Preparation::Reuse(slots) => slots,
                Preparation::New(owned) if index == N => self.publish::<P, B>(dir, owned),
                Preparation::New(owned) => self.publish::<P, ()>(dir, owned),
            }
        })
    }
}

impl<'d, P, T: Copy, const I: u32, const G: u32> Drain<'d, P, T, I, G> {
    pub fn is_pending(&self) -> bool {
        self.arena
            .directory()
            .iter()
            .any(|entry| unsafe { entry.as_ref() }.is_pending())
    }

    pub fn pending(&self, key: &Key<'d, P, T, I, G>) -> Option<T> {
        let wire = key.wire();
        let dir = self.arena.directory();
        // SAFETY: Only a staged entry in this installation can issue the branded key.
        // The directory retains every published index and its stable entry until reset.
        let entry = unsafe { dir.get_unchecked(wire.index() as usize).as_ref() };
        entry.pending(wire)
    }
}

const _: () = {
    type Header = Group<u64, 32, 32>;
    assert!(mem::offset_of!(Header, next) == 2 * size_of::<usize>());
    assert!(align_of::<Header>() == 8);
    assert!(size_of::<Allocation<u64, 32, 32>>() == size_of::<usize>());
};
