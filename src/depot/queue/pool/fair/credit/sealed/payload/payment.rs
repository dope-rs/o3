use std::num::NonZero;

use crate::{
    depot::{
        self,
        index::Initialized,
        queue::{
            links,
            pool::fair::credit::sealed::payload::{
                Domain, Parts,
                keys::{Key, State},
            },
        },
    },
    mem::{self, credit::fair, rc},
};

pub(super) struct Row<L> {
    pub(super) state: State<L>,
    leases: Domain<()>,
    parts: [Domain<Option<NonZero<usize>>>; 2],
}

impl<L> Row<L> {
    pub(super) const fn new(state: State<L>) -> Self {
        Self {
            state,
            leases: Domain::new(()),
            parts: [const { Domain::new(None) }; 2],
        }
    }

    pub(super) fn is_held(&self) -> bool {
        !mem::raw::Edge::is_empty(&self.leases)
            || !mem::raw::Edge::is_empty(&self.parts[0])
            || !mem::raw::Edge::is_empty(&self.parts[1])
    }
}

type Input<'a, H, T, A> = (Key<'a, H, T>, fair::Value<A>);
type Split<'a, H, T> = (Key<'a, H, T>, Parts<'a, H, T>);
type Transfer<'a, H, T> = (Parts<'a, H, T>, rc::Release);

#[must_use]
pub struct Payment<'a, H, T, A, const FIRST: bool> {
    owner: Key<'a, H, T>,
    amount: fair::Value<A>,
}

#[must_use]
pub struct Loan<'a, H, T, A>(Payment<'a, H, T, A, false>);

#[repr(transparent)]
#[must_use]
pub struct Portion<'a, H, T, const BYTES: bool>(Key<'a, H, T>);

impl<'a, H, T, A: mem::raw::Amount<2, usize>, const FIRST: bool> Payment<'a, H, T, A, FIRST> {
    pub fn new(admitted: depot::raw::Proof<Input<'a, H, T, A>, Initialized<Self>>) -> Self {
        let (owner, amount) = admitted.into_inner();
        Self { owner, amount }
    }

    pub fn amount(&self) -> fair::Value<A> {
        self.amount
    }

    fn hold(&self) -> Result<Parts<'a, H, T>, rc::Error> {
        let [value, byte] = &self.owner.row().parts;
        let [_, values, bytes] = mem::raw::Amount::get(self.amount);
        let values = NonZero::new(values);
        if values.is_some() {
            value.hold::<FIRST>()?;
        }
        let bytes = if let Some(units) = NonZero::new(bytes) {
            if let Err(cause) = byte.hold::<FIRST>() {
                if values.is_some() {
                    let _ = value.release();
                }
                return Err(cause);
            }
            byte.add::<FIRST>(units);
            Some(Portion(self.owner))
        } else {
            None
        };
        let values = values.map(|units| {
            value.add::<FIRST>(units);
            Portion(self.owner)
        });
        Ok((values, bytes))
    }

    pub fn try_split(self) -> Result<Split<'a, H, T>, rc::Error> {
        let parts = self.hold()?;
        if parts.0.is_some() || parts.1.is_some() {
            self.owner.activate::<FIRST>();
        }
        Ok((self.owner, parts))
    }
}

impl<'a, H, T, A> Payment<'a, H, T, A, false> {
    pub fn try_lease(self) -> Result<Loan<'a, H, T, A>, rc::Error> {
        self.owner.row().leases.hold::<false>()?;
        self.owner.activate::<false>();
        Ok(Loan(self))
    }
}

impl<'a, H, T, A: mem::raw::Amount<2, usize>> Loan<'a, H, T, A> {
    pub fn resident(&self) -> Key<'a, H, T> {
        self.0.owner
    }

    pub fn amount(&self) -> fair::Value<A, false> {
        self.0.amount.retained()
    }

    pub fn release(self) -> rc::Release {
        self.0.owner.row().leases.release()
    }

    pub fn try_split(self) -> Result<Transfer<'a, H, T>, (Self, rc::Error)> {
        match self.0.hold() {
            Ok(parts) => Ok((parts, self.release())),
            Err(cause) => Err((self, cause)),
        }
    }
}

impl<'a, H, T, const BYTES: bool> Portion<'a, H, T, BYTES> {
    pub fn release(self) -> (Key<'a, H, T>, Option<fair::Units<BYTES>>) {
        let part = &self.0.row().parts[BYTES as usize];
        let units = match part.release() {
            rc::Release::Last => part.saved.take().map(fair::Units),
            rc::Release::Shared => None,
        };
        (self.0, units)
    }
}

impl<H, T> Portion<'_, H, T, true> {
    pub fn try_clone(&self) -> Result<Self, rc::Error> {
        unsafe { mem::raw::Edge::try_retain(&self.0.row().parts[1])? };
        Ok(Self(self.0))
    }
}

const _: () = {
    type Part<'a> = Portion<'a, (), links::Index, true>;
    assert!(size_of::<Option<Part<'_>>>() == size_of::<usize>());
};
