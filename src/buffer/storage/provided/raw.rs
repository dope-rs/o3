use std::{
    cell,
    fmt::Debug,
    marker,
    mem::{ManuallyDrop, MaybeUninit, align_of, needs_drop, offset_of, size_of, take},
    num::{self, NonZero},
    ops, pin, ptr, slice,
};

use crate::{
    alloc::{self, tail},
    base::cell::{brand, region},
    buffer::storage::{
        provided::{self, account, fixed, view},
        regions,
    },
    buffer::{self, bytes, resident, storage, write::consume},
    mem::{self, slot},
};

use consume::scope;
use provided::{Frozen, Mutable, Sealed};

type Link<L> = ptr::NonNull<Entry<L>>;
struct Node<'d, L: Layout, const READY: bool> {
    entry: Link<L>,
    scope: marker::PhantomData<fn(&'d L) -> &'d L>,
}
type Empty<'d, L> = Node<'d, L, false>;
type Ready<'d, L> = Node<'d, L, true>;

/// Inactive allocation; no item or charge exists outside its private scope.
#[repr(transparent)]
pub struct Arena<T, C = (), L: Layout = cell::Cell<u32>> {
    entries: tail::Block<Header<C, L>, MaybeUninit<Slot<T, L>>, num::NonZero<u32>>,
}

#[repr(C)]
struct Header<C, L: Layout, S = MaybeUninit<State<L>>> {
    state: S,
    context: C,
    layout: marker::PhantomData<L>,
}

pub struct Scope<'d, T, L: Layout> {
    scope: marker::PhantomData<fn(&'d ()) -> &'d ()>,
    slots: slice::Iter<'d, Slot<T, L>>,
}

pub struct Allocation<T, C, L: Layout> {
    memory: tail::Uninit<Header<C, L>, Slot<T, L>, num::NonZero<u32>>,
}

impl<T, C, L: Layout> Arena<T, C, L> {
    /// Allocates the exact arena before its context is constructed.
    pub fn try_allocate(entries: num::NonZero<u32>) -> Result<Allocation<T, C, L>, alloc::Error> {
        Ok(Allocation {
            memory: tail::Plan::try_new(entries)?.try_allocate()?,
        })
    }

    pub fn context(&self) -> &C {
        &tail::View::new(&self.entries).header().context
    }
    pub fn capacity(&self) -> num::NonZero<u32> {
        self.entries.extent()
    }
    pub fn into_context(self) -> C {
        self.entries.into_header().context
    }

    fn scope_in<S, R>(
        &mut self,
        state: pin::Pin<&mut S>,
        resident: L::Shared,
        run: impl for<'d> FnOnce(
            region::Token<region::Identity<'d>>,
            Root<'d, T, C, L>,
            pin::Pin<&'d mut S>,
        ) -> R,
    ) -> R {
        let mut input = (self, state);
        region::Token::scope_pinned(pin::Pin::new(&mut input), |token, input| {
            let (arena, state) = input.get_mut();
            // SAFETY: the complete generative call borrows this inactive allocation;
            // the hidden scope reclaims every issued capability before it returns.
            let (root, scope) = unsafe { arena.enter(arena.capacity().get(), resident) };
            let result = run(token, root, state.as_mut());
            for _item in scope {}
            result
        })
    }
}

impl<T, C, L: Layout> Allocation<T, C, L> {
    pub fn initialize(self, context: C) -> Arena<T, C, L> {
        Arena {
            entries: self.memory.init(Header {
                state: MaybeUninit::uninit(),
                context,
                layout: marker::PhantomData,
            }),
        }
    }
}

impl<T, C: buffer::raw::Fixed<T>> Arena<T, C, ()> {
    /// Limits distinct accounted slots to `accounts`, capped by this arena's capacity.
    pub fn run<S, O: fixed::Operation<S, T, C>>(
        &mut self,
        state: pin::Pin<&mut S>,
        accounts: u32,
        terminal: &mut O::Terminal,
        op: O,
    ) -> O::Output {
        let resident = self.context().resident();
        let mut input = (self, state, terminal);
        brand::Identity::scope_pinned(pin::Pin::new(&mut input), |token, regions, input| {
            let (arena, state, terminal) = input.get_mut();
            // SAFETY: this sole generation borrow retains the allocation until
            // the operation ends and the hidden scope reclaims every slot.
            let (arena, scope) = unsafe { arena.enter(accounts, resident) };
            let terminal = fixed::Loan {
                target: &mut **terminal,
                brand: regions.0.proof(),
            };
            let (output, mut end) = op.run(token, regions, arena, state.as_mut(), terminal);
            for item in scope {
                end.release(item.into_inner());
            }
            output
        })
    }
}

impl<'d, T, L: Layout> Iterator for Scope<'d, T, L> {
    type Item = slot::Occupied<'d, T>;

    fn next(&mut self) -> Option<Self::Item> {
        for slot in self.slots.by_ref() {
            // SAFETY: the callback ended all issued access; budgets and the
            // operation's final authority remain alive throughout reclamation.
            if let Some(item) = unsafe { Entry::revoke(slot) } {
                return Some(item);
            }
        }
        None
    }
}

const _: () = {
    assert!(!needs_drop::<State<()>>());
    assert!(size_of::<Arena<(), (), ()>>() == size_of::<usize>());
    assert!(size_of::<Root<'_, (), (), ()>>() == size_of::<usize>());
};

impl<T, C> Arena<T, C> {
    /// # Safety
    /// End every issued access, then fully consume the returned scope while budgets remain live.
    pub unsafe fn enter_scope(&mut self) -> (Root<'_, T, C>, Scope<'_, T, cell::Cell<u32>>) {
        // SAFETY: the caller retains this inactive arena and executes the
        // returned terminal after all issued access ends, before releasing it.
        unsafe { self.enter(self.capacity().get(), ()) }
    }

    pub fn scope<S, R>(
        &mut self,
        state: pin::Pin<&mut S>,
        run: impl for<'d> FnOnce(
            region::Token<region::Identity<'d>>,
            Root<'d, T, C>,
            pin::Pin<&'d mut S>,
        ) -> R,
    ) -> R {
        self.scope_in(state, (), run)
    }
}
impl<T, C: buffer::raw::Fixed<T>> Arena<T, C, ()> {
    pub fn scope<S, R>(
        &mut self,
        state: pin::Pin<&mut S>,
        run: impl for<'d> FnOnce(
            region::Token<region::Identity<'d>>,
            Root<'d, T, C, ()>,
            pin::Pin<&'d mut S>,
        ) -> R,
    ) -> R {
        let resident = self.context().resident();
        self.scope_in(state, resident, run)
    }
}

#[repr(C, align(8))]
pub(super) struct Slot<T, L: Layout> {
    entry: Entry<L>,
    item: cell::UnsafeCell<MaybeUninit<T>>,
}

impl<T> Slot<T, cell::Cell<u32>> {
    pub(super) fn set_resident(&self, resident: u32) {
        self.entry.resident.set(MaybeUninit::new(resident));
    }
}

impl<T, L: Layout> Slot<T, L> {
    /// # Safety
    /// The caller exclusively owns the initialized item after all projections end.
    unsafe fn occupied(&self) -> slot::Occupied<'_, T> {
        // SAFETY: the slot retains this item at its final address for the exclusive loan.
        unsafe { slot::raw::Vacant::new(&mut *self.item.get()).assume_init() }
    }
}

/// Borrowed access to the exact active header and slot layout.
#[repr(transparent)]
pub struct Root<'d, T, C = (), L: Layout = cell::Cell<u32>> {
    view: tail::View<'d, Header<C, L, State<L>>, Slot<T, L>, num::NonZero<u32>>,
    slots: SlotDomain<'d, T, L>,
}

impl<T, C, L: Layout> Arena<T, C, L> {
    /// # Safety
    /// Retain this inactive arena until all issued access ends and the scope is fully consumed.
    /// Fixed `resident` equals this context's admitted ceiling; budgets outlive reclamation.
    pub(super) unsafe fn enter<'d>(
        &'d mut self,
        limit: u32,
        resident: L::Shared,
    ) -> (Root<'d, T, C, L>, Scope<'d, T, L>) {
        const {
            assert!(size_of::<Header<C, L>>() == size_of::<Header<C, L, State<L>>>());
            assert!(align_of::<Header<C, L>>() == align_of::<Header<C, L, State<L>>>());
            assert!(
                offset_of!(Header<C, L>, context) == offset_of!(Header<C, L, State<L>>, context)
            );
        }
        let capacity = self.entries.extent();
        let pointer = tail::View::new(&self.entries).as_ptr();
        let (header, values) = self.entries.parts_mut();
        let header = ptr::from_mut(header).cast::<Header<C, L, State<L>>>();
        // SAFETY: both header layouts place the live context at the same offset.
        // The exclusive arena borrow initializes state before lending the header.
        let header = unsafe {
            (&raw mut (*header).state).write(State {
                domain: Domain::new(resident, limit.min(capacity.get())),
                free: cell::Cell::new(None),
            });
            &*header
        };
        let mut free = None;
        for slot in values.iter_mut() {
            let entry = ptr::NonNull::from(slot).cast::<Entry<L>>();
            // SAFETY: this generation exclusively initializes each complete slot;
            // its item remains in UnsafeCell<MaybeUninit<T>> until insertion.
            unsafe {
                entry.as_ptr().write(Entry::new(
                    pointer.cast(),
                    L::EMPTY,
                    MaybeUninit::new(Data { free }),
                ))
            };
            free = Some(entry);
        }
        header.state.free.set(free);
        // SAFETY: every Entry is initialized; the remaining Slot fields are
        // PhantomData and UnsafeCell<MaybeUninit<T>>, which admit uninitialized bytes.
        let slots =
            unsafe { slice::from_raw_parts(values.as_ptr().cast::<Slot<T, L>>(), values.len()) };
        (
            Root {
                // SAFETY: this original allocation now contains the admitted active layout.
                view: unsafe { tail::View::from_raw(pointer) },
                slots: marker::PhantomData,
            },
            Scope {
                scope: marker::PhantomData,
                slots: slots.iter(),
            },
        )
    }
}

impl<'d, T, C, L: Layout> Root<'d, T, C, L> {
    pub fn context(&self) -> &'d C {
        &self.view.header().context
    }
    pub fn capacity(&self) -> num::NonZero<u32> {
        self.view.len_proof().extent()
    }
    fn next_free<X: Copy>(&self, context: X) -> Option<Vacant<'d, T, L, X>> {
        let state = &self.view.header().state;
        let entry = state.free.get()?;
        // SAFETY: the free head is the complete slot from this typed arena.
        let slot = unsafe { entry.cast::<Slot<T, L>>().as_ref() };
        // SAFETY: a free slot contains its original free successor.
        state
            .free
            .set(unsafe { slot.entry.data.get().assume_init().free });
        Some(Vacant { slot, context })
    }
    pub fn pop_returned(&self) -> Option<T> {
        let state = &self.view.header().state;
        let head = state.domain.pop_returned()?;
        // SAFETY: this domain contains only complete slots of this arena.
        let slot = unsafe { head.cast::<Slot<T, L>>().as_ref() };
        // SAFETY: the detached slot owns its item after every external and account edge ended.
        let value = unsafe { slot.take() };
        state.push_free(Empty {
            entry: head,
            scope: marker::PhantomData,
        });
        Some(value)
    }
    pub fn has_returned(&self) -> bool {
        self.view.header().state.domain.tail.get().is_some()
    }
}

impl<T, C, L: Layout> Clone for Root<'_, T, C, L> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T, C, L: Layout> Copy for Root<'_, T, C, L> {}

impl<'d, T, C> Root<'d, T, C> {
    pub fn vacant(&self) -> Option<Vacant<'d, T>> {
        self.next_free(())
    }
}

impl<'d, T, C> Root<'d, T, C, ()> {
    pub fn try_vacant(&self) -> Result<Vacant<'d, T, (), &'d C>, fixed::Full> {
        self.next_free(self.context()).ok_or(fixed::Full {
            capacity: self.capacity(),
        })
    }
}

/// Free slots and fixed extent belong to the inactive-item arena.
#[repr(C)]
pub(super) struct State<L: Layout> {
    pub(super) domain: Domain<L>,
    free: cell::Cell<Option<Link<L>>>,
}

/// Last-edge accounting and returned slots share one owning domain.
#[repr(C)]
pub(super) struct Domain<L: Layout> {
    head: cell::Cell<MaybeUninit<Link<L>>>,
    pub(super) tail: cell::Cell<Option<Link<L>>>,
    pub(super) accounted: cell::Cell<u32>,
    pub(super) limit: u32,
    pub(super) resident: L::Shared,
}

impl<L: Layout> State<L> {
    fn push_free(&self, node: Empty<'_, L>) {
        // SAFETY: this affine vacancy retains its exact detached slot.
        unsafe { node.entry.as_ref() }
            .data
            .set(MaybeUninit::new(Data {
                free: self.free.get(),
            }));
        self.free.set(Some(node.entry));
    }

    /// # Safety
    /// This domain is the first field of the original owning item arena.
    pub(super) unsafe fn from_domain<'d>(domain: ptr::NonNull<Domain<L>>) -> &'d Self {
        // SAFETY: this pointer retains the original header allocation and State is its first field.
        unsafe { domain.cast::<Self>().as_ref() }
    }
}

impl<L: Layout> Domain<L> {
    pub(super) fn new(resident: L::Shared, limit: u32) -> Self {
        Self {
            head: cell::Cell::new(MaybeUninit::uninit()),
            tail: cell::Cell::new(None),
            accounted: cell::Cell::new(0),
            limit,
            resident,
        }
    }

    pub(super) fn pop_returned(&self) -> Option<Link<L>> {
        let tail = self.tail.get()?;
        // SAFETY: a tail proves an initialized head in this same domain.
        let head = unsafe { self.head.get().assume_init() };
        if head == tail {
            self.tail.set(None);
        } else {
            // SAFETY: finish initialized the successor of every nontail entry.
            let next = unsafe { head.as_ref().data.get().assume_init().returned };
            self.head.set(MaybeUninit::new(next));
        }
        Some(head)
    }

    fn finish(&self, node: Ready<'_, L>) {
        if let Some(last) = self.tail.get() {
            // SAFETY: the old tail gains its first initialized successor.
            unsafe { last.as_ref() }.data.set(MaybeUninit::new(Data {
                returned: node.entry,
            }));
        } else {
            self.head.set(MaybeUninit::new(node.entry));
        }
        self.tail.set(Some(node.entry));
    }
}

type SlotDomain<'d, T, L> = marker::PhantomData<fn(&'d Slot<T, L>) -> &'d Slot<T, L>>;

/// A live edge retains the slot and its paying budget.
#[derive(Debug)]
#[repr(transparent)]
pub struct Registration<'d, L: Layout = cell::Cell<u32>> {
    count: mem::raw::Count,
    pub(super) scope: marker::PhantomData<fn(&'d L) -> &'d L>,
}

/// The hidden scope's authority to reclaim an initialized item.
#[derive(Clone, Copy)]
pub(super) enum Phase {
    Empty,
    ReturnOnLastAccount,
    Occupied,
}

/// An account can only exist while the slot is detached from both lists.
pub(super) union Data<L: Layout> {
    pub(super) free: Option<Link<L>>,
    pub(super) returned: Link<L>,
}

#[repr(C, align(8))]
pub(super) struct Entry<L: Layout = cell::Cell<u32>> {
    count: mem::raw::Count,
    pub(super) state: cell::Cell<Phase>,
    pub(super) resident: L::Slot,
    pub(super) data: cell::Cell<MaybeUninit<Data<L>>>,
    pub(super) domain: ptr::NonNull<Domain<L>>,
}

impl<'d, L: Layout> Registration<'d, L> {
    pub(in crate::buffer) fn payer(owner: &mem::raw::Owner<Self>) -> resident::Budget<'d> {
        // SAFETY: this live owner retains the original entry allocation and budget for its generation.
        unsafe { owner.as_ptr().cast::<Entry<L>>().as_ref().payer() }
    }

    pub(in crate::buffer) fn resident(owner: &mem::raw::Owner<Self>) -> usize {
        // SAFETY: this live owner retains the original entry and its admitted resident ceiling.
        unsafe { owner.as_ptr().cast::<Entry<L>>().as_ref().capacity() as usize }
    }
}

impl<'d, L: Layout> Slice<&[u8], &'_ Owner<'d, L>> {
    pub(in crate::buffer) fn try_register<A, F, T>(
        &self,
        budget: resident::Budget<'d>,
        admit: A,
        place: &mut MaybeUninit<T>,
    ) -> Result<ops::ControlFlow<A::Declined>, account::Cause>
    where
        A: resident::Admission,
        F: From<storage::Shared<Option<mem::raw::Owner<Registration<'d, L>>>>>,
        T: From<F>,
    {
        if self.bytes.is_empty() {
            place.write(T::from(F::from(storage::Shared::<
                Option<mem::raw::Owner<Registration<'d, L>>>,
            >::new())));
            return Ok(ops::ControlFlow::Continue(()));
        }
        use buffer::raw::Policy as _;
        use mem::raw::Edge as _;
        let pointer = self.owner.entry;
        // SAFETY: the owner retains this scope's stable slot. Occupied
        // registrations remain shared; admission invokes no user callbacks.
        let entry: &'d Entry<L> = unsafe { pointer.as_ref() };
        if !entry.is_empty() {
            // SAFETY: the live account keeps this slot detached with its original paying budget.
            let paying = unsafe { entry.payer() };
            if !ptr::eq(paying.core(), budget.core()) {
                return Err(account::Cause::Foreign);
            }
            if let ops::ControlFlow::Break(declined) = admit.check(budget, 0) {
                return Ok(ops::ControlFlow::Break(declined));
            }
            // SAFETY: the slot owner retains this proved live registration;
            // no callbacks or edge releases intervene before the increment.
            unsafe { entry.try_retain() }.map_err(account::Cause::Retain)?;
        } else {
            let domain = unsafe { entry.domain.as_ref() };
            let count = domain.accounted.get();
            let limit = domain.limit;
            if count >= limit {
                return Err(account::Cause::Exhausted { count, limit });
            }
            // SAFETY: the admitted projection fits this slot's initialized ceiling,
            // and the nonempty prefix retains at least one byte of that projection.
            let resident = unsafe { NonZero::new_unchecked(entry.capacity()) };
            if let ops::ControlFlow::Break(declined) = admit.check(budget, resident.get() as usize)
            {
                return Ok(ops::ControlFlow::Break(declined));
            }
            let charge = budget
                .try_acquire(resident)
                .map_err(account::Cause::Budget)?;
            domain.accounted.set(count + 1);
            // SAFETY: detached data has the exact Budget size and alignment; this stores its original authority.
            unsafe {
                entry
                    .data
                    .as_ptr()
                    .cast::<resident::Budget<'d>>()
                    .write(charge.into())
            };
            // SAFETY: the detached slot owns the debit and its count is still empty.
            unsafe { entry.activate() };
        }
        // SAFETY: admission transfers one edge to the first field of this repr(C) entry.
        let owner = unsafe { mem::raw::Owner::from_raw(pointer.cast()) };
        // SAFETY: the counted edge retains the same slot as these admitted prefix bytes.
        let extent = unsafe { regions::Extent::from_bytes(self.bytes).bind(Some(owner)) };
        place.write(T::from(F::from(extent)));
        Ok(ops::ControlFlow::Continue(()))
    }
}

impl<L: Layout> Entry<L> {
    pub(super) fn new(
        domain: ptr::NonNull<Domain<L>>,
        resident: L::Slot,
        data: MaybeUninit<Data<L>>,
    ) -> Self {
        Self {
            count: mem::raw::Count::empty(),
            state: cell::Cell::new(Phase::Empty),
            resident,
            data: cell::Cell::new(data),
            domain,
        }
    }

    /// # Safety
    /// Admission initialized this u32 ceiling and the slot cannot be reused during the borrow.
    pub(super) unsafe fn capacity(&self) -> u32 {
        unsafe { L::resident(&self.resident, &self.domain.as_ref().resident) }
    }

    /// # Safety
    /// This exact live registration retains its original budget throughout 'd.
    unsafe fn payer<'d>(&self) -> resident::Budget<'d> {
        unsafe { self.data.as_ptr().cast::<resident::Budget<'d>>().read() }
    }

    /// # Safety
    /// All charged access ended and the original paying budget remains alive until this debit is returned.
    unsafe fn refund(&self) {
        // SAFETY: terminal or last-edge ownership retains the original initialized budget and capacity.
        unsafe { self.payer().release(self.capacity() as usize) };
    }

    /// # Safety
    /// The native terminal ended every projection and account in this generation.
    pub(super) unsafe fn refund_ended(&self) {
        if !matches!(self.state.get(), Phase::Empty) && !mem::raw::Edge::is_empty(self) {
            // SAFETY: the terminal owns all remaining charged edges, including forgotten ones.
            unsafe { self.refund() };
        }
    }

    /// # Safety
    /// The owner must retain the sole live external edge, consumed exactly once here.
    pub(super) unsafe fn release(owner: &mut Owner<'_, L>) {
        // SAFETY: the owner retains the sole external edge to the live slot.
        let entry = unsafe { owner.entry.as_ref() };
        if mem::raw::Edge::is_empty(entry) {
            unsafe { entry.domain.as_ref() }.finish(Ready {
                entry: owner.entry,
                scope: marker::PhantomData,
            });
        } else {
            entry.state.set(Phase::ReturnOnLastAccount);
        }
    }

    /// # Safety
    /// The hidden scope has ended every issued access to the complete slot.
    pub(super) unsafe fn revoke<'d, T>(slot: &'d Slot<T, L>) -> Option<slot::Occupied<'d, T>> {
        let entry = &slot.entry;
        match entry.state.get() {
            Phase::Empty => None,
            Phase::ReturnOnLastAccount | Phase::Occupied => {
                if !mem::raw::Edge::is_empty(entry) {
                    // SAFETY: the ended scope owns even forgotten account edges.
                    // No issued access or count operation survives reclamation;
                    // the next generation initializes this slot before reuse.
                    unsafe { entry.refund() };
                }
                // SAFETY: this ended generation owns the initialized item until its release.
                Some(unsafe { slot.occupied() })
            }
        }
    }
}

impl<T, L: Layout> Slot<T, L> {
    /// # Safety
    /// The caller detached this returned slot and exclusively owns its initialized item.
    pub(super) unsafe fn take(&self) -> T {
        // SAFETY: the detached slot owns the item until this move.
        let value = unsafe { self.occupied() }.into_inner();
        self.entry.state.set(Phase::Empty);
        value
    }
}

impl<'d, L: Layout> Ready<'d, L> {
    pub(super) fn publish(
        self,
        view: buffer::raw::Projection<'d, '_>,
    ) -> Slice<&'d mut [u8], Owner<'d, L>> {
        // SAFETY: publication consumes the detached initialized slot for this projection.
        unsafe { self.entry.as_ref() }.state.set(Phase::Occupied);
        Slice::new(
            view,
            Owner {
                entry: self.entry,
                scope: marker::PhantomData,
            },
        )
    }
}

// SAFETY: an Entry's count is embedded for the entire same-owner scope.
unsafe impl<L: Layout> mem::raw::Edge for Entry<L> {
    fn count(&self) -> &mem::raw::Count {
        &self.count
    }
}

// SAFETY: every account edge retains this exact slot and embedded count.
unsafe impl<L: Layout> mem::raw::Edge for Registration<'_, L> {
    fn count(&self) -> &mem::raw::Count {
        &self.count
    }
}

// SAFETY: account edges retain the initialized debit; its finalizer owns both
// refunds before returning the slot, without callbacks or premature reuse.
unsafe impl<'d, L: Layout> mem::raw::Target for Registration<'d, L> {
    unsafe fn destroy(pointer: ptr::NonNull<Self>) {
        // SAFETY: activation issued this pointer from the complete repr(C) entry.
        let pointer = pointer.cast::<Entry<L>>();
        // SAFETY: the last counted edge ended and set this registration's count to zero.
        let entry = unsafe { pointer.as_ref() };
        let domain = unsafe { entry.domain.as_ref() };
        domain.accounted.set(domain.accounted.get() - 1);
        // SAFETY: this last live edge owns the registration's remaining debit.
        unsafe { entry.refund() };
        if matches!(entry.state.get(), Phase::ReturnOnLastAccount) {
            domain.finish(Ready {
                entry: pointer,
                scope: marker::PhantomData,
            });
        }
    }
}

const _: () = {
    assert!(size_of::<Data<()>>() == size_of::<resident::Budget<'_>>());
    assert!(align_of::<Data<()>>() == align_of::<resident::Budget<'_>>());
    assert!(size_of::<Data<cell::Cell<u32>>>() == size_of::<resident::Budget<'_>>());
    assert!(align_of::<Data<cell::Cell<u32>>>() == align_of::<resident::Budget<'_>>());
};

const _: () = {
    assert!(size_of::<Entry>() == 4 * size_of::<usize>());
    assert!(size_of::<Entry<()>>() == 3 * size_of::<usize>());
    assert!(align_of::<Entry>() == 8);
};

/// Static storage layout for a provided registration.
pub trait Layout: Sealed + Debug + Unpin {
    type Slot;
    type Shared;
    const EMPTY: Self::Slot;
    /// # Safety
    /// This slot holds its admitted live projection.
    unsafe fn resident(slot: &Self::Slot, shared: &Self::Shared) -> u32;
}

impl Layout for () {
    type Slot = ();
    type Shared = NonZero<u32>;
    const EMPTY: () = ();
    unsafe fn resident(_: &(), shared: &Self::Shared) -> u32 {
        shared.get()
    }
}

impl Layout for cell::Cell<u32> {
    type Slot = cell::Cell<MaybeUninit<u32>>;
    type Shared = ();
    const EMPTY: Self::Slot = cell::Cell::new(MaybeUninit::uninit());
    unsafe fn resident(slot: &Self::Slot, _: &()) -> u32 {
        // SAFETY: publication initialized this exact slot's admitted capacity.
        unsafe { slot.get().assume_init() }
    }
}

impl<L: Layout> Clone for Data<L> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<L: Layout> Copy for Data<L> {}

/// One live external edge branded by its arena allocation.
#[derive(Debug)]
pub struct Owner<'d, L: Layout = cell::Cell<u32>> {
    pub(super) entry: ptr::NonNull<Entry<L>>,
    pub(super) scope: marker::PhantomData<fn(&'d L) -> &'d L>,
}

const _: () = assert!(size_of::<Owner<'_>>() == size_of::<usize>());

impl<L: Layout> regions::End for Owner<'_, L> {
    const EMPTY: Option<Self> = None;
}

impl<L: Layout> buffer::Residency for Owner<'_, L> {
    fn resident(&self) -> usize {
        // SAFETY: the external edge retains the slot and its admitted resident ceiling.
        unsafe { self.entry.as_ref().capacity() as usize }
    }
}

impl<L: Layout> Drop for Owner<'_, L> {
    fn drop(&mut self) {
        // SAFETY: Drop consumes this owner's sole live external edge exactly once.
        unsafe { Entry::release(self) };
    }
}

impl<L: Layout> buffer::Residency for &Owner<'_, L> {
    fn resident(&self) -> usize {
        (**self).resident()
    }
}

pub struct Vacant<'d, T, L: Layout = cell::Cell<u32>, C: Copy = ()> {
    pub(super) slot: &'d Slot<T, L>,
    pub(super) context: C,
}

impl<T, L: Layout, C: Copy> Drop for Vacant<'_, T, L, C> {
    fn drop(&mut self) {
        // SAFETY: this typed vacancy originates in the owning item arena.
        unsafe { State::from_domain(self.slot.entry.domain) }.push_free(Empty {
            entry: ptr::NonNull::from(self.slot).cast(),
            scope: marker::PhantomData,
        });
    }
}

impl<'d, T, L: Layout, C: Copy> Vacant<'d, T, L, C> {
    fn ready(self) -> Ready<'d, L> {
        let slot = ManuallyDrop::new(self).slot;
        Ready {
            entry: ptr::NonNull::from(slot).cast(),
            scope: marker::PhantomData,
        }
    }
}

impl<'d, T: AsMut<[u8]>> Vacant<'d, T> {
    pub fn try_insert(
        self,
        item: T,
        resident: u32,
    ) -> Result<
        Slice<&'d mut [u8], Owner<'d, cell::Cell<u32>>>,
        crate::mem::Rejected<T, view::LengthError>,
    > {
        let slot = self.slot;
        // SAFETY: this vacancy exclusively owns the detached slot throughout projection.
        let item = unsafe { (*slot.item.get()).write(item) };
        buffer::raw::Limit::scope(resident, |limit| {
            let view = match limit.try_project(item.as_mut()) {
                Ok(view) => view,
                Err(error) => {
                    // SAFETY: the rejected projection ended its borrow. Move the item
                    // back before the vacancy returns its original slot to the free list.
                    let item = unsafe { (*slot.item.get()).assume_init_read() };
                    return Err(crate::mem::Rejected::new(item, error));
                }
            };
            slot.set_resident(resident);
            Ok(self.ready().publish(view))
        })
    }
}

impl<'d, T, C> Vacant<'d, T, (), &'d C> {
    pub fn context(&self) -> &'d C {
        self.context
    }

    /// # Safety
    /// Own this context's completed item with its initialized prefix and exact fixed layout.
    pub(in crate::buffer) unsafe fn insert_fixed(
        self,
        item: T,
    ) -> Slice<&'d mut [u8], Owner<'d, ()>>
    where
        C: buffer::raw::Fixed<T>,
    {
        // SAFETY: the fixed arena initialized every slot with its admitted resident ceiling.
        let resident = unsafe { self.slot.entry.capacity() };
        let context = self.context;
        buffer::raw::Limit::scope(resident, |limit| {
            // SAFETY: the detached vacancy exclusively owns this final item address for 'd.
            let item = unsafe { (*self.slot.item.get()).write(item) };
            // SAFETY: the native admission and this vacancy retain the same context and layout.
            self.ready()
                .publish(unsafe { context.project(item, limit) })
        })
    }
}

const _: () = {
    assert!(offset_of!(Slot<u8, ()>, item) == size_of::<Entry<()>>());
    assert!(offset_of!(Slot<u64, cell::Cell<u32>>, item) == size_of::<Entry>());
    assert!(size_of::<Vacant<'_, ()>>() == size_of::<usize>());
    assert!(size_of::<Vacant<'_, (), (), &'_ ()>>() == 2 * size_of::<usize>());
};

#[derive(Debug)]
#[repr(C)]
pub struct Slice<B, O> {
    pub(super) bytes: B,
    pub(super) owner: O,
}

impl<'d, L: Layout> Slice<&'d mut [u8], Owner<'d, L>> {
    pub(super) const fn new(view: buffer::raw::Projection<'d, '_>, owner: Owner<'d, L>) -> Self {
        Self {
            bytes: view.into_inner(),
            owner,
        }
    }

    pub fn as_slice(&self) -> &[u8] {
        self.bytes
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        self.bytes
    }

    pub fn try_take(
        &mut self,
        amount: NonZero<usize>,
    ) -> Result<Slice<&'_ mut [u8], &'_ Owner<'d, L>>, consume::Error> {
        Slice::take_from(&mut self.bytes, &self.owner, amount)
    }

    pub fn chunks_mut<'a>(
        &'a mut self,
        size: NonZero<usize>,
    ) -> impl Iterator<Item = Slice<&'a mut [u8], &'a Owner<'d, L>>> {
        let owner = &self.owner;
        bytes::ChunksMut::new(take(&mut self.bytes), size).map(move |bytes| Slice { bytes, owner })
    }

    pub fn try_account(
        self,
        budget: &resident::Budget<'d>,
    ) -> Result<
        storage::Shared<Option<mem::raw::Owner<Registration<'d, L>>>>,
        crate::mem::Rejected<Slice<&'d mut [u8], Owner<'d, L>>, account::Cause>,
    > {
        match (Slice {
            bytes: self.as_slice(),
            owner: &self.owner,
        })
        .try_account(budget)
        {
            Ok(owner) => Ok(owner),
            Err(error) => Err(crate::mem::Rejected::new(self, error)),
        }
    }

    pub fn into_shared(self) -> storage::Shared<Owner<'d, L>> {
        // SAFETY: this slice transfers the initialized slice with the external edge that retains it.
        unsafe { regions::Extent::from_bytes(self.bytes).bind(self.owner) }
    }
}

// SAFETY: this slice retains the exact exclusive slice and its provided owner.
unsafe impl<L: Layout> buffer::raw::Consume for Slice<&'_ mut [u8], Owner<'_, L>> {
    fn consume<const MAX: u32>(prefix: buffer::raw::Input<&mut Self, scope::Prefix<MAX>>) {
        let (source, proof) = prefix.into_parts();
        // SAFETY: projection retains this owner's unchanged exclusive byte extent.
        <&mut [u8] as buffer::raw::Consume>::consume(unsafe {
            buffer::raw::Input::from_parts(&mut source.bytes, proof)
        });
    }
}

// SAFETY: narrowing this disjoint slice keeps its owned or borrowed slot edge, even when empty.
unsafe impl<O> buffer::raw::Store for Slice<&mut [u8], O> {
    fn restrict(slice: buffer::raw::Input<&mut Self, ops::Range<usize>>) {
        let (source, proof) = slice.into_parts();
        // SAFETY: the selection belongs to these bytes and the owner stays in place.
        let slice = unsafe { buffer::raw::Input::from_parts(&mut source.bytes, proof) };
        <&mut [u8] as buffer::raw::Store>::project(slice);
    }
}

impl<B: AsRef<[u8]>, O> AsRef<[u8]> for Slice<B, O> {
    fn as_ref(&self) -> &[u8] {
        self.bytes.as_ref()
    }
}

impl<O> AsMut<[u8]> for Slice<&mut [u8], O> {
    fn as_mut(&mut self) -> &mut [u8] {
        self.bytes
    }
}

impl<L: Layout> ops::Deref for Slice<&'_ mut [u8], Owner<'_, L>> {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.bytes
    }
}

impl<B, O: buffer::Residency> buffer::Residency for Slice<B, O> {
    fn resident(&self) -> usize {
        self.owner.resident()
    }
}

const _: () = {
    let word = size_of::<usize>();
    assert!(size_of::<Slice<&'_ mut [u8], Owner<'_, cell::Cell<u32>>>>() == 3 * word);
    assert!(
        size_of::<
            crate::mem::Rejected<Slice<&'_ mut [u8], Owner<'_, cell::Cell<u32>>>, account::Cause>,
        >() == 6 * word
    );
    assert!(
        size_of::<
            Result<
                storage::Shared<Option<mem::raw::Owner<Registration<'_, cell::Cell<u32>>>>>,
                crate::mem::Rejected<
                    Slice<&'_ mut [u8], Owner<'_, cell::Cell<u32>>>,
                    account::Cause,
                >,
            >,
        >() == 6 * word
    );
};

impl<'a, 'd, L: Layout> Slice<&'a mut [u8], &'a Owner<'d, L>> {
    fn take_from<'bytes: 'a>(
        bytes: &mut &'bytes mut [u8],
        owner: &'a Owner<'d, L>,
        amount: NonZero<usize>,
    ) -> Result<Self, consume::Error> {
        consume::Error::check(amount.get(), bytes.len())?;
        let source = take(bytes);
        // SAFETY: the check admitted this unchanged slice before its exclusive split.
        let (head, tail) = unsafe { source.split_at_mut_unchecked(amount.get()) };
        *bytes = tail;
        Ok(Self { bytes: head, owner })
    }
}

impl<'a, 'd, L: Layout> Mutable<'d> for Slice<&'a mut [u8], &'a Owner<'d, L>> {
    type Account = storage::Shared<Option<mem::raw::Owner<Registration<'d, L>>>>;
    type Frozen = Slice<&'a [u8], &'a Owner<'d, L>>;
    type Prefix<'b>
        = Slice<&'a mut [u8], &'a Owner<'d, L>>
    where
        Self: 'b;

    fn try_take(&mut self, amount: NonZero<usize>) -> Result<Self::Prefix<'_>, consume::Error> {
        Slice::take_from(&mut self.bytes, self.owner, amount)
    }
}

impl<'a, 'd, L: Layout> From<Slice<&'a mut [u8], &'a Owner<'d, L>>>
    for Slice<&'a [u8], &'a Owner<'d, L>>
{
    fn from(prefix: Slice<&'a mut [u8], &'a Owner<'d, L>>) -> Self {
        let Slice { bytes, owner } = prefix;
        Self { bytes, owner }
    }
}

impl<'a, 'd, L: Layout> Frozen<'d> for Slice<&'a [u8], &'a Owner<'d, L>> {
    type Account = storage::Shared<Option<mem::raw::Owner<Registration<'d, L>>>>;

    fn try_account(
        &self,
        budget: &resident::Budget<'d>,
    ) -> Result<storage::Shared<Option<mem::raw::Owner<Registration<'d, L>>>>, account::Cause> {
        let mut owner = MaybeUninit::<Self::Account>::uninit();
        let ops::ControlFlow::Continue(()) =
            self.try_register::<_, Self::Account, Self::Account>(*budget, (), &mut owner)?;
        // SAFETY: successful accounting initialized this exact original output once.
        Ok(unsafe { owner.assume_init() })
    }
}

impl<'a, 'd, L: Layout> Slice<&'a [u8], &'a Owner<'d, L>> {
    pub(in crate::buffer) fn from_view(
        view: buffer::View<'a, storage::Shared<Owner<'d, L>>>,
    ) -> Self {
        Self {
            bytes: view.as_slice(),
            owner: view.source.owner(),
        }
    }
}

const _: () = {
    assert!(
        size_of::<Slice<&'_ mut [u8], &'_ Owner<'_, cell::Cell<u32>>>>() == 3 * size_of::<usize>()
    );
    assert!(size_of::<Slice<&'_ [u8], &'_ Owner<'_, cell::Cell<u32>>>>() == 3 * size_of::<usize>());
    assert!(
        size_of::<Result<Slice<&'_ mut [u8], &'_ Owner<'_, cell::Cell<u32>>>, consume::Error>>()
            == size_of::<Slice<&'_ mut [u8], &'_ Owner<'_, cell::Cell<u32>>>>()
    );
};

impl<L: Layout> buffer::Residency for Option<mem::raw::Owner<Registration<'_, L>>> {
    fn resident(&self) -> usize {
        self.as_ref().map_or(0, Registration::resident)
    }
}
