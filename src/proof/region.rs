use crate::proof;
use std::marker;

/// stays on its thread
///
/// ```compile_fail,E0277
/// use o3::proof::region;
///
/// fn away(here: region::Inborn) -> impl Send {
///     here
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Inborn(marker::PhantomData<*mut ()>);

impl Inborn {
    pub const NEW: Self = Self(marker::PhantomData);
}

/// the `K`th seed that came of splitting `P`, of another type than its twin
///
/// ```compile_fail,E0308
/// use o3::proof::region;
///
/// fn same(seed: region::Sprout<'_, ()>) {
///     let (mut one, two) = seed.split();
///     one = two;
/// }
/// ```
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Graft<P, const K: u8>(marker::PhantomData<P>);

/// neither shorter nor longer than its `'d`
///
/// ```compile_fail
/// use o3::proof::region;
///
/// fn shrink<'a: 'b, 'b>(seed: region::Sprout<'a, ()>) -> region::Sprout<'b, ()> {
///     seed
/// }
/// ```
///
/// one seed, one owner
///
/// ```compile_fail,E0382
/// use o3::proof::region;
///
/// fn twice(seed: region::Sprout<'_, ()>) {
///     let _ = seed.split();
///     let _ = seed.split();
/// }
/// ```
pub struct Sprout<'d, P>(marker::PhantomData<*mut (&'d (), P)>);

/// what runs in a region of its own
pub trait Enter<R: ?Sized>: Sized {
    type Bed<'d>: proof::Primal
    where
        Self: 'd,
        R: 'd;
    type Payout;
    fn run<'d>(
        self,
        seed: Sprout<'d, ()>,
        root: &'d mut R,
        bed: &'d mut Self::Bed<'d>,
    ) -> Self::Payout
    where
        Self: 'd;
}

impl Sprout<'_, ()> {
    pub fn enter<R: ?Sized, A: Enter<R>>(root: &mut R, start: A) -> A::Payout {
        use crate::proof::Primal as _;
        use std::mem::ManuallyDrop;
        const {
            use std::mem::needs_drop;
            assert!(
                !needs_drop::<A::Bed<'_>>(),
                "a bed is never dropped, `MaybeUninit` says so"
            );
        }
        let mut bed = ManuallyDrop::new(A::Bed::BLANK);
        start.run(Sprout::SEED, root, &mut bed)
    }
}

impl<'d, P> Sprout<'d, P> {
    const SEED: Self = Self(marker::PhantomData);

    pub fn split(self) -> (Sprout<'d, Graft<P, 0>>, Sprout<'d, Graft<P, 1>>) {
        (Sprout::SEED, Sprout::SEED)
    }
}

const _: () = {
    assert!(size_of::<Inborn>() == 0);
    assert!(size_of::<Sprout<'static, ()>>() == 0);
};
