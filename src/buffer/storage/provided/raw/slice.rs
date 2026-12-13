use crate::{
    buffer::{
        self, Accounted, resident,
        storage::{
            self,
            provided::{self, Frozen, Mutable, account, sealed},
        },
        write::consume,
    },
    mem,
};
use consume::scope;
use std::{
    cell, marker,
    mem::{size_of, take},
    num::NonZero,
    ops, ptr,
};

#[derive(Debug)]
#[repr(C)]
pub struct Slice<B, O> {
    bytes: B,
    owner: O,
}

impl<'d, B, L: super::Layout> Slice<B, super::Owner<'d, super::Open, L>> {
    pub fn bill<A: super::Bill>(self) -> Slice<B, super::Owner<'d, A, L>> {
        Slice {
            bytes: self.bytes,
            owner: self.owner.bill(),
        }
    }
}

impl<'d, A: super::Bill, L: super::Layout> Slice<&[u8], &'_ super::Owner<'d, A, L>> {
    pub(in crate::buffer) fn try_register<G: resident::Admission>(
        &self,
        budget: resident::Budget<'d, A::Payer>,
        admit: G,
    ) -> Result<ops::ControlFlow<G::Declined, Accounted<'d, L>>, account::Cause> {
        if self.bytes.is_empty() {
            return Ok(ops::ControlFlow::Continue(Accounted::<'d, L>::new()));
        }
        use buffer::raw::Policy as _;
        use mem::raw::Edge as _;
        let budget = budget.any();
        let pointer = self.owner.entry;
        // SAFETY: the owner retains this scope's stable slot. Occupied
        // registrations remain shared; admission invokes no user callbacks.
        let entry: &'d provided::raw::Entry<L> = unsafe { pointer.as_ref() };
        if !entry.is_empty() {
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
        Ok(ops::ControlFlow::Continue(unsafe {
            storage::raw::Extent::from_bytes(self.bytes).bind(Some(owner))
        }))
    }
}

impl<'d, L: super::Layout> Slice<&'d mut [u8], super::Owner<'d, super::Open, L>> {
    /// # Safety
    /// This initialized projection belongs to the detached entry's sole external edge.
    pub(in crate::buffer::storage::provided) unsafe fn publish<I>(
        slot: &'d sealed::Slot<L, I>,
        bytes: &'d mut [u8],
    ) -> Self {
        slot.entry.state.set(provided::raw::Phase::Occupied);
        Self {
            bytes,
            owner: super::Owner {
                entry: ptr::NonNull::from(slot).cast(),
                scope: marker::PhantomData,
            },
        }
    }
}

impl<'d, A, L: super::Layout> Slice<&'d mut [u8], super::Owner<'d, A, L>> {
    pub fn as_slice(&self) -> &[u8] {
        self.bytes
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        self.bytes
    }

    pub fn try_take(
        &mut self,
        amount: NonZero<usize>,
    ) -> Result<Slice<&'_ mut [u8], &'_ super::Owner<'d, A, L>>, consume::Error> {
        Slice::take_from(&mut self.bytes, &self.owner, amount)
    }

    pub fn chunks_mut<'a>(
        &'a mut self,
        size: NonZero<usize>,
    ) -> impl ExactSizeIterator<Item = Slice<&'a mut [u8], &'a super::Owner<'d, A, L>>> {
        let owner = &self.owner;
        take(&mut self.bytes)
            .chunks_mut(size.get())
            .map(move |bytes| Slice { bytes, owner })
    }

    pub fn into_shared(self) -> storage::Shared<super::Owner<'d, A, L>> {
        storage::Shared {
            bytes: storage::raw::Extent::from_bytes(self.bytes),
            owner: self.owner,
        }
    }
}

pub(in crate::buffer) struct Field<'a, 'd, P>(&'a mut &'d mut [u8], P);

impl<'a, 'd, P> Field<'a, 'd, P> {
    pub(in crate::buffer) fn into_parts(self) -> (&'a mut &'d mut [u8], P) {
        (self.0, self.1)
    }
}

fn inner<'a, 'd, O, P>(
    input: buffer::raw::Input<&'a mut Slice<&'d mut [u8], O>, P>,
) -> buffer::raw::Input<&'a mut &'d mut [u8], P> {
    let (source, proof) = input.into_parts();
    Field(&mut source.bytes, proof).into()
}

// SAFETY: this slice retains the exact exclusive slice and its provided owner.
unsafe impl<A, L: super::Layout> buffer::raw::Consume
    for Slice<&'_ mut [u8], super::Owner<'_, A, L>>
{
    fn consume<const MAX: u32>(prefix: buffer::raw::Input<&mut Self, scope::Prefix<MAX>>) {
        <&mut [u8] as buffer::raw::Consume>::consume(inner(prefix));
    }
}

// SAFETY: narrowing this disjoint slice keeps its owned or borrowed slot edge, even when empty.
unsafe impl<O> buffer::raw::Store for Slice<&mut [u8], O> {
    fn restrict(slice: buffer::raw::Input<&mut Self, ops::Range<usize>>) {
        <&mut [u8] as buffer::raw::Store>::project(inner(slice));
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

impl<A, L: super::Layout> ops::Deref for Slice<&'_ mut [u8], super::Owner<'_, A, L>> {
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
    type Source<'d> = Slice<&'d mut [u8], super::Owner<'d, super::Open>>;
    type Reject<'d> = mem::Rejected<Source<'d>, account::Cause>;
    let word = size_of::<usize>();
    assert!(size_of::<std::slice::ChunksMut<'_, u8>>() == 3 * word);
    assert!(size_of::<Source<'_>>() == 3 * word);
    assert!(size_of::<Reject<'_>>() == 6 * word);
    assert!(size_of::<Result<Accounted<'_, cell::Cell<u32>>, Reject<'_>>>() == 6 * word);
};

impl<'a, 'd, A, L: super::Layout> Slice<&'a mut [u8], &'a super::Owner<'d, A, L>> {
    fn take_from<'bytes: 'a>(
        bytes: &mut &'bytes mut [u8],
        owner: &'a super::Owner<'d, A, L>,
        amount: NonZero<usize>,
    ) -> Result<Self, consume::Error> {
        let bytes = consume::Error::take_mut(bytes, amount.get())?;
        Ok(Self { bytes, owner })
    }
}

impl<'a, 'd, A: super::Bill, L: super::Layout> Mutable<'d>
    for Slice<&'a mut [u8], &'a super::Owner<'d, A, L>>
{
    type Payer = A::Payer;
    type Account = Accounted<'d, L>;
    type Prefix<'b>
        = Self
    where
        Self: 'b;

    fn try_take(&mut self, amount: NonZero<usize>) -> Result<Self::Prefix<'_>, consume::Error> {
        Slice::take_from(&mut self.bytes, self.owner, amount)
    }
}

impl<'a, 'd, A, L: super::Layout> From<Slice<&'a mut [u8], &'a super::Owner<'d, A, L>>>
    for Slice<&'a [u8], &'a super::Owner<'d, A, L>>
{
    fn from(prefix: Slice<&'a mut [u8], &'a super::Owner<'d, A, L>>) -> Self {
        let Slice { bytes, owner } = prefix;
        Self { bytes, owner }
    }
}

impl<'a, 'd, A: super::Bill, L: super::Layout> Frozen<'d>
    for Slice<&'a [u8], &'a super::Owner<'d, A, L>>
{
    type Payer = A::Payer;
    type Account = Accounted<'d, L>;

    fn try_account(
        &self,
        budget: resident::Budget<'d, A::Payer>,
    ) -> Result<Self::Account, account::Cause> {
        let ops::ControlFlow::Continue(owner) = self.try_register(budget, ())?;
        Ok(owner)
    }
}

impl<'a, 'd, A, L: super::Layout> Slice<&'a [u8], &'a super::Owner<'d, A, L>> {
    pub(in crate::buffer) fn from_view(
        view: buffer::View<'a, storage::Shared<super::Owner<'d, A, L>>>,
    ) -> Self {
        Self {
            bytes: view.as_slice(),
            owner: view.source.owner(),
        }
    }
}

const _: () = {
    assert!(
        size_of::<Slice<&'_ mut [u8], &'_ super::Owner<'_, super::Open, cell::Cell<u32>>>>()
            == 3 * size_of::<usize>()
    );
    assert!(
        size_of::<Slice<&'_ [u8], &'_ super::Owner<'_, super::Open, cell::Cell<u32>>>>()
            == 3 * size_of::<usize>()
    );
    assert!(
        size_of::<
            Result<
                Slice<&'_ mut [u8], &'_ super::Owner<'_, super::Open, cell::Cell<u32>>>,
                consume::Error,
            >,
        >() == size_of::<Slice<&'_ mut [u8], &'_ super::Owner<'_, super::Open, cell::Cell<u32>>>>()
    );
};
