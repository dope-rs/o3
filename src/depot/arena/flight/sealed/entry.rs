use std::{
    cell::Cell,
    marker::PhantomData,
    mem::MaybeUninit,
    ptr::{self, NonNull},
};

use crate::{
    depot::arena::{
        flight::sealed::{
            ATTACHED, BOUND, Brand, FLAGS, Group, LEASED, PENDING, Port, RESERVED, RETIRED, Wire,
            backing::{Place, Staged},
            handles::Reserved,
        },
        slab,
    },
    mem::{Lease, Return, lease},
};

#[repr(C, align(8))]
pub(super) struct Entry<T: Copy, const I: u32, const G: u32> {
    value: Cell<MaybeUninit<T>>,
    word: Cell<*mut Group<T, I, G>>,
    wire: Cell<Wire<T, I, G>>,
}

#[repr(transparent)]
pub(super) struct Live<'d, P, T: Copy, const I: u32, const G: u32> {
    pub(super) entry: NonNull<Entry<T, I, G>>,
    pub(super) owner: Brand<'d, P, T>,
}

struct Head<'s, 'd, P, T: Copy, const I: u32, const G: u32> {
    group: NonNull<Group<T, I, G>>,
    owner: PhantomData<(&'s (), Brand<'d, P, T>)>,
}

#[repr(transparent)]
pub struct Vacant<'s, 'd, P, T: Copy, const I: u32, const G: u32, B = ()> {
    head: Lease<Head<'s, 'd, (P, B), T, I, G>, lease::Open>,
}

impl<T: Copy, const I: u32, const G: u32> Entry<T, I, G> {
    pub(super) fn new(index: u32, next: *mut Self) -> Self {
        Self {
            value: Cell::new(MaybeUninit::uninit()),
            word: Cell::new(next.cast()),
            wire: Cell::new(Wire::first(index)),
        }
    }

    pub(super) fn is_free(&self) -> bool {
        self.word.get().addr() & FLAGS == 0
    }

    pub(super) fn is_retired(&self) -> bool {
        self.word.get().addr() == RETIRED
    }

    pub(super) fn is_pending(&self) -> bool {
        self.word.get().addr() & PENDING != 0
    }

    pub(super) fn pending(&self, wire: Wire<T, I, G>) -> Option<T> {
        if !self.is_pending() || self.wire.get() != wire {
            return None;
        }
        Some(unsafe { self.value.get().assume_init() })
    }

    pub(super) fn is_attached<const STOPPED: bool>(&self) -> bool {
        let address = self.word.get().addr();
        let claims = if STOPPED { ATTACHED } else { RESERVED };
        address != RETIRED && address & claims == ATTACHED
    }

    /// # Safety
    /// The detached entry belongs to this group and has no remaining claims.
    pub(super) unsafe fn return_free(entry: NonNull<Self>, owner: &Group<T, I, G>) {
        unsafe { entry.as_ref() }.word.set(owner.free.get().cast());
        owner.free.set(entry.as_ptr());
    }

    /// # Safety
    /// The installed directory retains this entry through native quiescence.
    pub(super) unsafe fn finish(entry: NonNull<Self>) {
        let tagged = unsafe { entry.as_ref() }.word.get();
        if tagged.addr() & PENDING != 0 {
            unsafe { Self::settle::<PENDING>(entry, tagged) };
        }
    }

    /// # Safety
    /// This installation retains the original directory entry for the full brand.
    pub(super) unsafe fn bind<'d, P>(
        entry: NonNull<Self>,
        wire: Wire<T, I, G>,
    ) -> Option<Live<'d, P, T, I, G>> {
        let header = unsafe { entry.as_ref() };
        let tagged = header.word.get();
        if tagged.addr() & (PENDING | BOUND) != PENDING || header.wire.get() != wire {
            return None;
        }
        header.word.set(tagged.map_addr(|address| address | BOUND));
        Some(Live {
            entry,
            owner: PhantomData,
        })
    }

    unsafe fn settle<const MASK: usize>(entry: NonNull<Self>, tagged: *mut Group<T, I, G>) {
        let header = unsafe { entry.as_ref() };
        if tagged.addr() & FLAGS & !MASK != 0 {
            header.word.set(tagged.map_addr(|address| address & !MASK));
            return;
        }
        let owner = unsafe { &*tagged.map_addr(|address| address & !FLAGS) };
        if let Some(next) = header.wire.get().next() {
            header.wire.set(next);
            unsafe { Self::return_free(entry, owner) };
        } else {
            header.word.set(ptr::without_provenance_mut(RETIRED));
            owner.admission.set(owner.admission.get() - 1);
        }
    }
}

impl<P, T: Copy, const I: u32, const G: u32> Return for Head<'_, '_, P, T, I, G> {
    type Item = NonNull<Entry<T, I, G>>;

    fn return_item(self, entry: Self::Item) {
        unsafe { Entry::return_free(entry, self.group.as_ref()) };
    }
}

impl<'s, 'd, P, T: Copy, const I: u32, const G: u32, B: 'd> Vacant<'s, 'd, P, T, I, G, B> {
    /// # Safety
    /// The installed group stays leased for the vacancy and live for the brand.
    pub(super) unsafe fn new(group: NonNull<Group<T, I, G>>) -> Result<Self, slab::Vacancy> {
        let owner = unsafe { group.as_ref() };
        let Some(entry) = NonNull::new(owner.free.get()) else {
            return Err(if owner.admission.get() & !LEASED == 0 {
                slab::Vacancy::NoIdentity
            } else {
                slab::Vacancy::Full
            });
        };
        owner.free.set(unsafe { entry.as_ref() }.word.get().cast());
        let head = Head {
            group,
            owner: PhantomData,
        };
        Ok(Self {
            head: Lease::open(head, entry),
        })
    }

    pub(super) fn entry(&self) -> NonNull<Entry<T, I, G>> {
        *self.head.item()
    }

    pub(super) fn low(&self) -> u32 {
        unsafe { self.entry().as_ref() }.wire.get().expose() as u32
    }

    pub fn reserve<'q, R, F>(
        self,
        value: T,
        port: &'q Port<'d, P, T, I, G, R, F>,
    ) -> Reserved<'q, 'd, P, T, I, G> {
        Reserved::new(self.occupy(value), &port.issue())
    }

    pub fn fill<'q, R, F>(
        self,
        value: T,
        initial: B,
        port: &'q Port<'d, P, T, I, G, R, F>,
    ) -> Staged<'s, 'q, 'd, P, T, I, G, B, ()>
    where
        B: Copy,
    {
        let (place, slot) = Place::new(self);
        place.stage(value, slot.insert(initial), &port.issue())
    }

    pub(super) fn occupy(self, value: T) -> Live<'d, P, T, I, G> {
        let (head, entry) = self.head.into_parts();
        let header = unsafe { entry.as_ref() };
        header.value.set(MaybeUninit::new(value));
        header
            .word
            .set(head.group.as_ptr().map_addr(|address| address | RESERVED));
        Live {
            entry,
            owner: PhantomData,
        }
    }
}

impl<P, T: Copy, const I: u32, const G: u32> Live<'_, P, T, I, G> {
    fn get(&self) -> &Entry<T, I, G> {
        unsafe { self.entry.as_ref() }
    }

    pub(super) fn value(&self) -> T {
        unsafe { self.get().value.get().assume_init() }
    }

    pub(super) fn wire(&self) -> Wire<T, I, G> {
        self.get().wire.get()
    }

    pub(super) fn is_pending(&self) -> bool {
        self.get().is_pending()
    }

    pub(super) fn terminal(&self) {
        let word = &self.get().word;
        word.set(word.get().map_addr(|address| address & !PENDING));
    }

    pub(super) fn attachment(&self, group: NonNull<Group<T, I, G>>) -> Option<bool> {
        let address = self.get().word.get().addr();
        (address & !FLAGS == group.addr().get()).then_some(address & ATTACHED != 0)
    }

    pub(super) fn settle(
        self,
        group: NonNull<Group<T, I, G>>,
    ) -> Result<NonNull<Entry<T, I, G>>, Self> {
        let tagged = self.get().word.get();
        if tagged.addr() & !BOUND != group.addr().get() | ATTACHED {
            return Err(self);
        }
        unsafe { Entry::settle::<ATTACHED>(self.entry, tagged) };
        Ok(self.entry)
    }

    pub(super) fn release<const MASK: usize>(self) {
        unsafe { Entry::settle::<MASK>(self.entry, self.get().word.get()) };
    }
}

const _: () = {
    assert!(size_of::<Entry<u64, 32, 32>>() == 3 * size_of::<usize>());
    assert!(align_of::<Entry<u64, 32, 32>>() == 8);
    assert!(size_of::<Vacant<'static, 'static, (), u64, 32, 32>>() == 2 * size_of::<usize>());
    assert!(size_of::<Option<Live<'static, (), u64, 32, 32>>>() == size_of::<usize>());
};
