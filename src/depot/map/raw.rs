use std::{convert::Infallible, marker, mem, num, ptr};

use crate::{
    alloc,
    depot::{capacity, map},
};
pub(in crate::depot::map) fn scan<D: Directory, E, const SPARE: bool>(
    owner: &D,
    hash: u64,
    matches: impl Fn(Occupied) -> Result<bool, E>,
) -> Result<Option<map::Entry<Occupied, Vacant>>, E> {
    let width = owner.buckets();
    if width == 0 {
        return Ok(None);
    }
    let mask = width - 1;
    if SPARE {
        // SAFETY: SPARE retains a vacancy in this nonempty directory.
        return unsafe { scan_spare(owner, hash, mask, matches) }.map(Some);
    }
    let start = hash as usize & mask;
    let mut index = start;
    loop {
        if let Some(entry) = unsafe { at(owner, index, hash, &matches) }? {
            return Ok(Some(entry));
        }
        index = (index + 1) & mask;
        if index == start {
            return Ok(None);
        }
    }
}

/// # Safety
/// The mask is the nonempty directory's bucket count minus one; it retains a vacancy.
unsafe fn scan_spare<D: Directory, E>(
    owner: &D,
    hash: u64,
    mask: usize,
    matches: impl Fn(Occupied) -> Result<bool, E>,
) -> Result<map::Entry<Occupied, Vacant>, E> {
    let mut index = hash as usize & mask;
    loop {
        if let Some(entry) = unsafe { at(owner, index, hash, &matches) }? {
            return Ok(entry);
        }
        index = (index + 1) & mask;
    }
}

/// # Safety
/// The index is in this directory.
unsafe fn at<D: Directory, E>(
    owner: &D,
    index: usize,
    hash: u64,
    matches: &impl Fn(Occupied) -> Result<bool, E>,
) -> Result<Option<map::Entry<Occupied, Vacant>>, E> {
    Ok(match unsafe { owner.candidate(index, hash) } {
        Candidate::Vacant => Some(map::Entry::Vacant(unsafe { Vacant::new(index) })),
        Candidate::Occupied => {
            let bucket = unsafe { Occupied::new(index) };
            matches(bucket)?.then_some(map::Entry::Occupied(bucket))
        }
        Candidate::Skip => None,
    })
}

/// # Safety
/// This exact directory retains an occupied bucket admitted by matches and hash.
pub(in crate::depot::map) unsafe fn member<D: Directory>(
    owner: &D,
    hash: u64,
    matches: impl Fn(map::raw::Occupied) -> bool,
) -> map::raw::Occupied {
    let mask = owner.buckets() - 1;
    let mut index = hash as usize & mask;
    loop {
        if let Candidate::Occupied = unsafe { owner.candidate(index, hash) } {
            let bucket = unsafe { Occupied::new(index) };
            if matches(bucket) {
                return bucket;
            }
        }
        index = (index + 1) & mask;
    }
}

/// # Safety
/// The hole belongs to this nonempty directory, which retains a spare bucket.
pub(in crate::depot::map) unsafe fn close<D: Shift>(owner: &mut D, mut hole: map::raw::Vacant) {
    let mask = owner.buckets() - 1;
    loop {
        let mut next = (hole.index() + 1) & mask;
        loop {
            let Some(hash) = (unsafe { owner.hash(next) }) else {
                return;
            };
            let home = hash as usize & mask;
            if next.wrapping_sub(home) & mask > hole.index().wrapping_sub(home) & mask {
                let occupied = unsafe { map::raw::Occupied::new(next) };
                unsafe { owner.shift(&hole, &occupied, hash) };
                hole = unsafe { map::raw::Vacant::new(next) };
                break;
            }
            next = (next + 1) & mask;
        }
    }
}

type Fields<P> = alloc::raw::Tail<
    alloc::raw::Tail<alloc::raw::Layout<u8>, mem::MaybeUninit<u64>>,
    mem::MaybeUninit<P>,
>;

pub struct Layout<P> {
    bundle: alloc::raw::Bundle<Fields<P>>,
    buckets: usize,
    shape: Shape<P>,
}

#[repr(transparent)]
pub struct Shape<P> {
    plan: map::Plan,
    value: marker::PhantomData<fn() -> P>,
}

impl<P> Layout<P> {
    pub(crate) const fn bundle(&self) -> &alloc::raw::Bundle<Fields<P>> {
        &self.bundle
    }

    pub const fn buckets(&self) -> usize {
        self.buckets
    }

    pub const fn shape(&self) -> Shape<P> {
        self.shape
    }

    pub fn try_plan(plan: map::Plan) -> Result<Self, crate::alloc::Overflow> {
        let buckets = plan.buckets();
        let bundle = alloc::raw::Recipe::try_build(Self::recipe(buckets))?;
        Ok(Self {
            bundle,
            buckets,
            shape: Shape {
                plan,
                value: marker::PhantomData,
            },
        })
    }

    /// # Safety
    /// This exact plan and payload recipe previously passed layout admission.
    pub(in crate::depot::map) unsafe fn restore(plan: map::Plan) -> Self {
        let buckets = plan.buckets();
        let bundle = unsafe { alloc::raw::Recipe::build(Self::recipe(buckets)) };
        Self {
            bundle,
            buckets,
            shape: Shape {
                plan,
                value: marker::PhantomData,
            },
        }
    }

    fn recipe(buckets: usize) -> impl alloc::raw::Recipe<Fields = Fields<P>> {
        use alloc::raw::Recipe as _;

        alloc::raw::Root::<u8>::new(buckets)
            .tail::<mem::MaybeUninit<u64>>(buckets)
            .tail::<mem::MaybeUninit<P>>(buckets)
    }
}

impl<P> Shape<P> {
    pub const fn capacity(self) -> capacity::Count {
        self.plan.capacity()
    }

    pub fn layout(self) -> Layout<P> {
        // SAFETY: this value-bound shape was admitted with the same recipe.
        unsafe { Layout::restore(self.plan) }
    }
}

impl<P> Clone for Shape<P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P> Copy for Shape<P> {}

impl<P> alloc::raw::Recipe for Layout<P> {
    type Fields = Fields<P>;

    fn try_build(self) -> Result<alloc::raw::Bundle<Self::Fields>, alloc::Overflow> {
        Ok(self.bundle)
    }

    unsafe fn build(self) -> alloc::raw::Bundle<Self::Fields> {
        self.bundle
    }
}

/// # Safety
/// The owner loan retains the same directory and occupied payloads. Projection must preserve their exact owner, bucket, and initialized lifetime.
/// If `SPARE` is true, every nonempty directory retains a vacancy; if `NONEMPTY` is true, its bucket count is nonzero throughout the query.
pub unsafe trait Query: Sized {
    /// Carries the owner's nonempty-directory vacancy guarantee into probing.
    const SPARE: bool = false;
    const NONEMPTY: bool = false;

    type Payload;
    type Value;
    type Occupied;

    fn table(&self) -> &map::raw::Table<Self::Payload>;

    fn value(entry: map::Found<&Self>) -> &Self::Value;

    fn occupied(entry: map::Found<Self>) -> Self::Occupied;

    fn find(self, hash: u64, matches: impl Fn(&Self::Value) -> bool) -> Option<Self::Occupied> {
        self.try_find(hash, move |value| Ok::<_, Infallible>(matches(value)))
            .unwrap_or_else(|never| match never {})
    }

    fn try_find<E>(
        self,
        hash: u64,
        matches: impl Fn(&Self::Value) -> Result<bool, E>,
    ) -> Result<Option<Self::Occupied>, E> {
        let Some(map::Entry::Occupied(bucket)) = query(&self, hash, &matches)? else {
            return Ok(None);
        };
        Ok(Some(Self::occupied(map::Found {
            owner: self,
            bucket,
        })))
    }
}

/// Carries the original owner into its insertion capability.
/// # Safety
/// Insertion must retain the vacancy in the same owner and publish its exact hash and payload before making the bucket occupied.
pub unsafe trait Insertion: Query {
    type Vacant;

    fn vacant(entry: map::Vacancy<Self>, hash: u64) -> Option<Self::Vacant>;

    fn entry(
        self,
        hash: u64,
        matches: impl Fn(&Self::Value) -> bool,
    ) -> map::Entry<Self::Occupied, Option<Self::Vacant>> {
        self.try_entry(hash, move |value| Ok::<_, Infallible>(matches(value)))
            .unwrap_or_else(|never| match never {})
    }

    fn try_entry<E>(
        self,
        hash: u64,
        matches: impl Fn(&Self::Value) -> Result<bool, E>,
    ) -> Result<map::Entry<Self::Occupied, Option<Self::Vacant>>, E> {
        let entry = query(&self, hash, &matches)?;
        drop(matches);
        Ok(match entry {
            Some(map::Entry::Occupied(bucket)) => {
                map::Entry::Occupied(Self::occupied(map::Found {
                    owner: self,
                    bucket,
                }))
            }
            Some(map::Entry::Vacant(bucket)) => map::Entry::Vacant(bucket.admit(self, hash)),
            None => map::Entry::Vacant(None),
        })
    }

    fn reserve(
        self,
        hash: u64,
        matches: impl Fn(&Self::Value) -> bool,
    ) -> map::Entry<(), Option<Self::Vacant>> {
        let entry = query(&self, hash, |value| Ok::<_, Infallible>(matches(value)))
            .unwrap_or_else(|never| match never {});
        match entry {
            Some(map::Entry::Occupied(_)) => map::Entry::Occupied(()),
            Some(map::Entry::Vacant(bucket)) => map::Entry::Vacant(bucket.admit(self, hash)),
            None => map::Entry::Vacant(None),
        }
    }
}

#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct Occupied(num::NonZero<u32>);

#[repr(transparent)]
pub struct Vacant(u32);

impl Occupied {
    /// # Safety
    /// `index` is below the bucket count of the retained `Layout` directory (at most 2^31).
    /// That exact directory retains its initialized occupied bucket until use.
    pub const unsafe fn new(index: usize) -> Self {
        Self(unsafe { num::NonZero::<u32>::new_unchecked(index as u32 + 1) })
    }

    pub const fn index(&self) -> usize {
        self.0.get() as usize - 1
    }
}

impl Vacant {
    pub const fn index(&self) -> usize {
        self.0 as usize
    }

    /// `index` identifies a vacant bucket in a directory made by `Plan`.
    pub(crate) const unsafe fn new(index: usize) -> Self {
        Self(index as u32)
    }
}

const EMPTY: u8 = 1 << 7;

pub struct Table<P> {
    controls: ptr::NonNull<u8>,
    hashes: ptr::NonNull<mem::MaybeUninit<u64>>,
    payloads: ptr::NonNull<mem::MaybeUninit<P>>,
    buckets: usize,
}

/// Mutates one directory and its reverse indices under the same owner.
/// # Safety
/// Exclusive mutations must preserve the retained table allocation and every occupied payload. Shifts must update the exact directory and reverse indices.
pub unsafe trait Mutation: map::raw::Query {
    /// # Safety
    /// The caller preserves the exact directory and its live payloads.
    unsafe fn table_mut(&mut self) -> &mut Table<Self::Payload>;
    /// # Safety
    /// Both buckets belong to this owner; `next` is live with `hash`, and `hole` is vacant.
    unsafe fn shift(&mut self, hole: &map::raw::Vacant, next: &map::raw::Occupied, hash: u64);
}

pub struct Hole<Q> {
    owner: Q,
}

impl<P> Table<P> {
    pub(crate) fn try_new(layout: map::raw::Layout<P>) -> Result<Self, alloc::Exhausted> {
        let fields = layout.bundle().try_allocate()?;
        // SAFETY: allocation binds these exact planes and bucket count to this layout.
        Ok(unsafe { Self::from_fields(fields, layout.buckets()) })
    }

    /// # Safety
    /// These exact planes and bucket count were admitted by one `Layout`: zero or a power of two, at most 2^31.
    /// All planes stay live, disjoint and exclusively owned through access and destruction; controls start uninitialized.
    pub unsafe fn from_fields(
        fields: alloc::raw::Fields<'_, <map::raw::Layout<P> as alloc::raw::Recipe>::Fields>,
        buckets: usize,
    ) -> Self {
        let table = Self {
            controls: fields.prior().prior().root(),
            hashes: fields.prior().tail(),
            payloads: fields.tail(),
            buckets,
        };
        if table.buckets != 0 {
            unsafe { ptr::write_bytes(table.controls.as_ptr(), EMPTY, table.buckets) };
        }
        table
    }

    pub const fn base(&self) -> ptr::NonNull<u8> {
        self.controls
    }
}

impl<P> Table<P> {
    /// # Safety
    /// This nonempty directory retains a vacant bucket.
    pub(in crate::depot::map) unsafe fn vacant(&self, hash: u64) -> Vacant {
        let mask = self.buckets - 1;
        let mut index = hash as usize & mask;
        while unsafe { self.is_occupied(index) } {
            index = (index + 1) & mask;
        }
        unsafe { Vacant::new(index) }
    }

    /// # Safety
    /// `index` must identify a bucket in this table.
    pub(crate) unsafe fn is_occupied(&self, index: usize) -> bool {
        unsafe { *self.controls.as_ptr().add(index) != EMPTY }
    }

    /// # Safety
    /// The bucket identifies an initialized payload in this exact live directory.
    pub unsafe fn payload(&self, bucket: &map::raw::Occupied) -> &P {
        let index = bucket.index();
        unsafe { (&*self.payloads.as_ptr().add(index)).assume_init_ref() }
    }

    /// # Safety
    /// The unchanged directory retains at least one initialized payload.
    pub(in crate::depot::map) unsafe fn minimum<K: Ord + ?Sized>(&self) -> Occupied
    where
        P: std::borrow::Borrow<K>,
    {
        let mut index = 0;
        // SAFETY: an occupied bucket exists before the retained directory ends.
        while !unsafe { self.is_occupied(index) } {
            index += 1;
        }
        let mut selected = unsafe { Occupied::new(index) };
        for index in index + 1..self.buckets {
            if unsafe { self.is_occupied(index) } {
                let candidate = unsafe { Occupied::new(index) };
                let value =
                    <P as std::borrow::Borrow<K>>::borrow(unsafe { self.payload(&candidate) });
                let minimum =
                    <P as std::borrow::Borrow<K>>::borrow(unsafe { self.payload(&selected) });
                if value < minimum {
                    selected = candidate;
                }
            }
        }
        selected
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &P> {
        (0..self.buckets).filter_map(|index| {
            if !unsafe { self.is_occupied(index) } {
                return None;
            }
            Some(unsafe { self.payload(&map::raw::Occupied::new(index)) })
        })
    }
}

impl<P> Table<P> {
    /// # Safety
    /// The bucket is occupied and initialized in this live directory; mutation preserves its hash and ownership.
    pub unsafe fn payload_mut(&mut self, bucket: &map::raw::Occupied) -> &mut P {
        let index = bucket.index();
        unsafe { (&mut *self.payloads.as_ptr().add(index)).assume_init_mut() }
    }

    pub fn clear(&mut self) {
        if !mem::needs_drop::<P>() {
            // SAFETY: this exclusive owner retains the complete control plane;
            // P has no destruction obligation before its membership is cleared.
            unsafe { self.controls.as_ptr().write_bytes(EMPTY, self.buckets) };
            return;
        }
        for index in 0..self.buckets {
            if !unsafe { self.is_occupied(index) } {
                continue;
            }
            unsafe {
                self.controls.as_ptr().add(index).write(EMPTY);
                (&mut *self.payloads.as_ptr().add(index)).assume_init_drop();
            }
        }
    }

    /// Publishes one bucket and returns its initialized value under the original loan.
    /// # Safety
    /// The bucket is vacant in this directory and was probed for this exact hash.
    pub unsafe fn insert(&mut self, bucket: map::raw::Vacant, hash: u64, payload: P) -> &mut P {
        let index = bucket.index();
        let hashes = self.hashes;
        let payloads = self.payloads;
        let controls = self.controls;
        unsafe {
            hashes
                .as_ptr()
                .add(index)
                .write(mem::MaybeUninit::new(hash));
            payloads
                .as_ptr()
                .add(index)
                .write(mem::MaybeUninit::new(payload));
            controls.as_ptr().add(index).write((hash >> 57) as u8);
            (&mut *payloads.as_ptr().add(index)).assume_init_mut()
        }
    }

    /// # Safety
    /// Both buckets belong to this directory; `next` is initialized with `hash`, and `hole` is vacant.
    pub unsafe fn shift(
        &mut self,
        hole: &map::raw::Vacant,
        next: &map::raw::Occupied,
        hash: u64,
    ) -> (map::raw::Occupied, &mut P) {
        let hole = hole.index();
        let next = next.index();
        unsafe {
            let payload = self.payloads.as_ptr().add(next).read();
            self.hashes
                .as_ptr()
                .add(hole)
                .write(mem::MaybeUninit::new(hash));
            self.payloads.as_ptr().add(hole).write(payload);
            let control = *self.controls.as_ptr().add(next);
            self.controls.as_ptr().add(hole).write(control);
            self.controls.as_ptr().add(next).write(EMPTY);
            (
                map::raw::Occupied::new(hole),
                (&mut *self.payloads.as_ptr().add(hole)).assume_init_mut(),
            )
        }
    }
}

impl<Q: Mutation> Hole<Q> {
    /// # Safety
    /// The bucket is occupied in this exact owner; a spare bucket terminates backshift.
    pub unsafe fn remove(mut owner: Q, bucket: map::raw::Occupied) -> Q::Payload {
        let value = unsafe {
            owner
                .table_mut()
                .payloads
                .as_ptr()
                .add(bucket.index())
                .read()
                .assume_init()
        };
        Self::close(owner, bucket);
        value
    }

    pub(crate) unsafe fn retire(owner: Q, bucket: map::raw::Occupied)
    where
        Q::Payload: Copy,
    {
        Self::close(owner, bucket);
    }

    fn close(mut owner: Q, bucket: map::raw::Occupied) {
        let index = bucket.index();
        unsafe { owner.table_mut().controls.as_ptr().add(index).write(EMPTY) };
        let mut hole = Self { owner };
        // SAFETY: the original owner retains this exact directory after vacating its live bucket.
        unsafe { close(&mut hole, map::raw::Vacant::new(index)) };
    }
}

// SAFETY: Hole retains the original mutation owner and its unchanged directory.
unsafe impl<Q: Mutation> Directory for Hole<Q> {
    fn buckets(&self) -> usize {
        self.owner.table().buckets
    }

    unsafe fn hash(&self, index: usize) -> Option<u64> {
        unsafe { self.owner.table().hash(index) }
    }
}

// SAFETY: Mutation updates the exact retained directory and its reverse indices.
unsafe impl<Q: Mutation> Shift for Hole<Q> {
    unsafe fn shift(&mut self, hole: &Vacant, next: &Occupied, hash: u64) {
        unsafe { self.owner.shift(hole, next, hash) };
    }
}

const _: () = {
    assert!(mem::size_of::<Table<u64>>() == 4 * mem::size_of::<usize>());
    assert!(mem::size_of::<Hole<&mut map::flat::Table<u64>>>() == mem::size_of::<usize>());
};

/// Physical access retained by one scalar directory owner.
/// # Safety
/// The extent is zero or a power of two at most 2^31; occupied buckets retain initialized same-owner records and stable identities under shared loans. Hashes select placement, not initialization.
pub(in crate::depot::map) unsafe trait Directory {
    fn buckets(&self) -> usize;

    /// # Safety
    /// The index is below this directory's bucket count.
    unsafe fn hash(&self, index: usize) -> Option<u64>;

    /// Vacant names an empty bucket; Occupied and Skip name initialized same-owner records.
    /// # Safety
    /// The index is below the retained bucket count; Occupied may include hash false positives.
    unsafe fn candidate(&self, index: usize, hash: u64) -> Candidate {
        match unsafe { self.hash(index) } {
            None => Candidate::Vacant,
            Some(actual) => {
                if actual == hash {
                    Candidate::Occupied
                } else {
                    Candidate::Skip
                }
            }
        }
    }
}

pub(in crate::depot::map) enum Candidate {
    Occupied,
    Vacant,
    Skip,
}

/// Exclusive bucket mutation under the original directory owner.
///
/// # Safety
/// Shifting preserves every live record and updates any reverse directory.
pub(in crate::depot::map) unsafe trait Shift: Directory {
    /// # Safety
    /// Both buckets belong to this owner; next is occupied and hole is vacant.
    unsafe fn shift(&mut self, hole: &map::raw::Vacant, next: &map::raw::Occupied, hash: u64);
}

// SAFETY: Table retains the exact initialized control, hash and payload planes.
unsafe impl<P> Directory for map::raw::Table<P> {
    fn buckets(&self) -> usize {
        self.buckets
    }

    unsafe fn hash(&self, index: usize) -> Option<u64> {
        if unsafe { *self.controls.as_ptr().add(index) } == 1 << 7 {
            None
        } else {
            Some(unsafe { (*self.hashes.as_ptr().add(index)).assume_init() })
        }
    }

    unsafe fn candidate(&self, index: usize, hash: u64) -> Candidate {
        let control = unsafe { *self.controls.as_ptr().add(index) };
        if control == 1 << 7 {
            Candidate::Vacant
        } else if control == (hash >> 57) as u8
            && unsafe { (*self.hashes.as_ptr().add(index)).assume_init() } == hash
        {
            Candidate::Occupied
        } else {
            Candidate::Skip
        }
    }
}

/// # Safety
/// The retained owner has a nonempty directory with a vacant bucket until consumption.
pub(crate) unsafe fn spare<Q: map::raw::Query>(
    owner: Q,
    hash: u64,
    matches: impl Fn(&Q::Value) -> bool,
) -> Result<map::Vacancy<Q, u64>, Q::Occupied> {
    let table = owner.table();
    let entry = unsafe {
        scan_spare(table, hash, table.buckets - 1, |bucket| {
            Ok::<_, Infallible>(matches(Q::value(map::Found {
                owner: &owner,
                bucket,
            })))
        })
    }
    .unwrap_or_else(|never| match never {});
    match entry {
        map::Entry::Occupied(bucket) => {
            drop(matches);
            Err(Q::occupied(map::Found { owner, bucket }))
        }
        map::Entry::Vacant(bucket) => Ok(map::Vacancy {
            owner,
            bucket,
            phase: hash,
        }),
    }
}

fn query<Q: map::raw::Query, E>(
    owner: &Q,
    hash: u64,
    matches: impl Fn(&Q::Value) -> Result<bool, E>,
) -> Result<Option<map::Entry<Occupied, Vacant>>, E> {
    let matches = |bucket| matches(Q::value(map::Found { owner, bucket }));
    if Q::NONEMPTY && Q::SPARE {
        let table = owner.table();
        // SAFETY: the same owner retains a nonempty directory and a physical vacancy.
        return unsafe { scan_spare(table, hash, table.buckets - 1, matches) }.map(Some);
    }
    if Q::SPARE {
        scan::<_, _, true>(owner.table(), hash, matches)
    } else {
        scan::<_, _, false>(owner.table(), hash, matches)
    }
}

impl Vacant {
    fn admit<Q: map::raw::Insertion>(self, owner: Q, hash: u64) -> Option<Q::Vacant> {
        Q::vacant(
            map::Vacancy {
                owner,
                bucket: self,
                phase: (),
            },
            hash,
        )
    }
}

const _: () = {
    assert!(size_of::<map::raw::Occupied>() == size_of::<u32>());
    assert!(size_of::<Option<map::raw::Occupied>>() == size_of::<map::raw::Occupied>());
    assert!(size_of::<map::raw::Vacant>() == size_of::<u32>());
    assert!(size_of::<Option<map::Entry<Occupied, Vacant>>>() == size_of::<u64>());
};
