use crate::{
    depot::{
        arena::linked,
        queue::{
            links,
            pool::fair::credit::{
                Header, Loan, Portion, Positive,
                sealed::payload::{Item, Live, Parts},
            },
        },
    },
    mem::{self, Return, lease, rc},
};

type Scalar<'s, 'd, H, A> = Loan<'s, Header<'d, H>, links::Index, A>;
type Part<'s, 'd, H, const BYTES: bool> = Portion<'s, Header<'d, H>, links::Index, BYTES>;

pub struct Claim<'s, 'd, H, A>(mem::Lease<Scalar<'s, 'd, H, A>, lease::Open>)
where
    A: mem::raw::Amount<2, usize>,
    &'s H: Return<Item = ()>;

pub struct DataEdge<'s, 'd, H, const BYTES: bool>(mem::Lease<Part<'s, 'd, H, BYTES>>)
where
    &'s H: Return<Item = ()>;

pub struct Split<'s, 'd, H>
where
    &'s H: Return<Item = ()>,
{
    pub values: Option<DataEdge<'s, 'd, H, false>>,
    pub bytes: Option<DataEdge<'s, 'd, H, true>>,
}

impl<'s, 'd, H> Split<'s, 'd, H>
where
    &'s H: Return<Item = ()>,
{
    pub(super) fn new((values, bytes): Parts<'s, Header<'d, H>, links::Index>) -> Self {
        Self {
            values: values.map(DataEdge::new),
            bytes: bytes.map(DataEdge::new),
        }
    }
}

impl<'s, H, const BYTES: bool> Return for Part<'s, '_, H, BYTES>
where
    &'s H: Return<Item = ()>,
{
    type Item = ();

    fn return_item(self, (): ()) {
        let (key, amount) = self.release();
        if let Some(amount) = amount
            && let Some(target) = key.settle(amount)
        {
            target.return_item(());
        }
    }
}

impl<'s, 'd, H, const BYTES: bool> DataEdge<'s, 'd, H, BYTES>
where
    &'s H: Return<Item = ()>,
{
    fn new(edge: Part<'s, 'd, H, BYTES>) -> Self {
        Self(mem::Lease::new(edge, ()))
    }
}

impl<'s, H> DataEdge<'s, '_, H, true>
where
    &'s H: Return<Item = ()>,
{
    pub fn try_clone(&self) -> Result<Self, rc::Error> {
        Ok(Self::new(self.0.sink().try_clone()?))
    }
}

impl<'s, H, A: mem::raw::Amount<2, usize>> Return for Scalar<'s, '_, H, A>
where
    &'s H: Return<Item = ()>,
{
    type Item = ();

    fn return_item(self, (): ()) {
        let key = self.resident();
        let amount = self.amount();
        if self.release() == rc::Release::Last {
            if let Some(target) = key.settle(amount) {
                target.return_item(());
            }
        } else {
            key.refund::<false>(amount);
        }
    }
}

impl<'s, 'd, H, A: Positive> Claim<'s, 'd, H, A>
where
    &'s H: Return<Item = ()>,
{
    pub(super) fn new(loan: Scalar<'s, 'd, H, A>) -> Self {
        Self(mem::Lease::open(loan, ()))
    }

    pub fn try_split(self) -> Result<Split<'s, 'd, H>, (Self, rc::Error)> {
        let (loan, ()) = self.0.into_parts();
        let (parts, _) = loan
            .try_split()
            .map_err(|(loan, cause)| (Self::new(loan), cause))?;
        Ok(Split::new(parts))
    }
}

pub struct Detached<'s, D, A, G> {
    pub(super) value: Live<'s, D, A>,
    pub(super) claim: G,
}

impl<'s, D, A: Copy, G> Detached<'s, D, A, G> {
    pub fn get(&self) -> &D {
        &self.value.get().0
    }

    pub fn into_parts(self) -> (D, G) {
        (self.value.into_inner().0, self.claim)
    }

    pub fn take_with(self) -> (D, linked::raw::Seat<'s, Item<D, A>, G>) {
        self.value.take_with(self.claim)
    }
}

impl<'s, 'd, D, H, A: Positive> Detached<'s, D, A, Claim<'s, 'd, H, A>>
where
    &'s H: Return<Item = ()>,
{
    pub fn try_split(self) -> Result<(D, Split<'s, 'd, H>), rc::Error> {
        match self.claim.try_split() {
            Ok(parts) => Ok((self.value.into_inner().0, parts)),
            Err((claim, cause)) => {
                drop(self.value);
                drop(claim);
                Err(cause)
            }
        }
    }
}
