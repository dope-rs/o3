use std::{
    marker::{PhantomData, PhantomPinned},
    mem::{ManuallyDrop, MaybeUninit, forget, offset_of},
    pin::Pin,
    ptr::NonNull,
};

use crate::{
    base::{
        Either,
        cell::region::{Identity, Seed},
        marker::ThreadBound,
        num,
    },
    mem::{
        Rejected,
        slot::{self, Occupied, Product, Vacant},
    },
};

#[repr(transparent)]
pub struct Leaf<T>(T);

#[repr(C)]
pub union Fork<L, R> {
    pub(in crate::mem::slot) left: ManuallyDrop<L>,
    pub(in crate::mem::slot) right: ManuallyDrop<R>,
}

pub struct Left<P>(PhantomData<P>);
pub struct Right<P>(PhantomData<P>);

pub trait Closed {}

impl<T> Closed for Leaf<T> {}
impl<L, R> Closed for Fork<L, R> {}
impl<P> Closed for Left<P> {}
impl<P> Closed for Right<P> {}
impl Closed for () {}

pub struct Retired<'a, S: Shape, W>(Arm<'a, S, W>);

pub trait Shape: Sized + Closed {
    type Index;
    const WIDTH: usize;
    fn branch(index: usize, bound: ThreadBound) -> Self::Index;
    fn retire<W: num::raw::Word>(arm: Retired<'_, Self, W>);
}

impl<T> Shape for Leaf<T> {
    type Index = ThreadBound;
    const WIDTH: usize = 1;

    fn branch(_: usize, bound: ThreadBound) -> ThreadBound {
        bound
    }

    fn retire<W: num::raw::Word>(Retired(arm): Retired<'_, Self, W>) {
        unsafe { arm.owner.value.cast::<T>().drop_in_place() };
    }
}

impl<L: Shape, R: Shape> Shape for Fork<L, R> {
    type Index = (usize, ThreadBound);
    const WIDTH: usize = L::WIDTH + R::WIDTH;

    fn branch(index: usize, bound: ThreadBound) -> Self::Index {
        (index, bound)
    }

    fn retire<W: num::raw::Word>(Retired(arm): Retired<'_, Self, W>) {
        match arm.split() {
            Either::Left(left) => L::retire(Retired(left)),
            Either::Right(right) => R::retire(Retired(right)),
        }
    }
}

pub trait Path<S>: Closed {
    type Value;
    const INDEX: usize;
}

impl<T> Path<Leaf<T>> for () {
    type Value = T;
    const INDEX: usize = 1;
}

impl<L, R, P: Path<L>> Path<Fork<L, R>> for Left<P> {
    type Value = P::Value;
    const INDEX: usize = P::INDEX;
}

impl<L: Shape, R, P: Path<R>> Path<Fork<L, R>> for Right<P> {
    type Value = P::Value;
    const INDEX: usize = L::WIDTH + P::INDEX;
}

pub struct Sum<S: Shape, W: num::raw::Word = u8> {
    value: MaybeUninit<S>,
    tag: W,
    bound: ThreadBound,
    _pin: PhantomPinned,
}

pub struct Anchor<'a, W> {
    value: NonNull<()>,
    tag: &'a mut W,
}

pub struct Arm<'a, S: Shape, W = u8, C = Anchor<'a, W>> {
    owner: C,
    index: S::Index,
    borrow: PhantomData<&'a mut (S, W)>,
}

pub struct Empty<'a, S: Shape, W: num::raw::Word = u8>(&'a mut Sum<S, W>);

type Invariant<G> = PhantomData<fn(G) -> G>;

pub struct Space<'a, S, G>(&'a mut MaybeUninit<S>, Invariant<G>, ThreadBound);
pub struct Reserve<'a, S, W, G>(&'a mut W, Invariant<(S, G)>, ThreadBound);
pub struct Publish<'a, S, W, G, T, D>(Reserve<'a, S, W, G>, Invariant<(T, D)>);

fn payload<S: Shape, P: Path<S>>(storage: &mut MaybeUninit<S>) -> &mut MaybeUninit<P::Value> {
    Vacant::new(storage).after::<(), P::Value>().value
}

impl<S: Shape, W: num::raw::Word> Default for Sum<S, W> {
    fn default() -> Self {
        const { assert!(S::WIDTH <= W::MAX.get()) };
        Self {
            value: MaybeUninit::uninit(),
            tag: W::ZERO,
            bound: ThreadBound::NEW,
            _pin: PhantomPinned,
        }
    }
}

impl<S: Shape, W: num::raw::Word> Sum<S, W> {
    fn code<P: Path<S>>() -> W {
        unsafe { W::from_offset(P::INDEX) }
    }

    pub fn new<P: Path<S>>(value: P::Value) -> Self {
        let mut root = Self::default();
        Empty(&mut root).insert::<P>(value);
        root
    }

    pub fn tag(&self) -> W {
        self.tag
    }

    pub fn read(&self) -> Option<Arm<'_, S, W, &Self>> {
        let index = self.tag.offset();
        (index != 0).then_some(Arm::new(self, index, self.bound))
    }

    pub fn edit(&mut self) -> Result<Arm<'_, S, W, &mut Self>, Empty<'_, S, W>> {
        let index = self.tag.offset();
        if index == 0 {
            Err(Empty(self))
        } else {
            let bound = self.bound;
            Ok(Arm::new(self, index, bound))
        }
    }

    pub fn select(self: Pin<&mut Self>) -> Option<Arm<'_, S, W>> {
        let this = unsafe { self.get_unchecked_mut() };
        let index = this.tag.offset();
        let owner = Anchor {
            value: NonNull::from_mut(&mut this.value).cast(),
            tag: &mut this.tag,
        };
        (index != 0).then_some(Arm::new(owner, index, this.bound))
    }
}

impl<S: Shape, W: num::raw::Word> Drop for Sum<S, W> {
    fn drop(&mut self) {
        if let Some(arm) = unsafe { Pin::new_unchecked(self) }.select() {
            S::retire(Retired(arm));
        }
    }
}

impl<S: Shape, W, C> Arm<'_, S, W, C> {
    fn new(owner: C, index: usize, bound: ThreadBound) -> Self {
        Self {
            owner,
            index: S::branch(index, bound),
            borrow: PhantomData,
        }
    }
}

impl<'a, L: Shape, R: Shape, W, C> Arm<'a, Fork<L, R>, W, C> {
    pub fn split(self) -> Either<Arm<'a, L, W, C>, Arm<'a, R, W, C>> {
        let (index, bound) = self.index;
        if index <= L::WIDTH {
            Either::Left(Arm::new(self.owner, index, bound))
        } else {
            Either::Right(Arm::new(self.owner, index - L::WIDTH, bound))
        }
    }
}

impl<T, W: num::raw::Word> Arm<'_, Leaf<T>, W> {
    pub fn value(&mut self) -> Pin<&mut T> {
        unsafe { Pin::new_unchecked(self.owner.value.cast::<T>().as_mut()) }
    }

    pub fn clear(self) {
        *self.owner.tag = W::ZERO;
        Leaf::retire(Retired(self));
    }

    pub fn take(self) -> T
    where
        T: Unpin,
    {
        *self.owner.tag = W::ZERO;
        unsafe { self.owner.value.cast::<T>().read() }
    }
}

impl<'a, T, S: Shape, W: num::raw::Word> Arm<'a, Leaf<T>, W, &'a Sum<S, W>> {
    pub fn get(&self) -> &'a T {
        unsafe { &*self.owner.value.as_ptr().cast() }
    }
}

impl<'a, T, S: Shape, W: num::raw::Word> Arm<'a, Leaf<T>, W, &'a mut Sum<S, W>> {
    pub fn get_mut(&mut self) -> &mut T {
        unsafe { &mut *self.owner.value.as_mut_ptr().cast() }
    }

    pub fn retag<P: Path<S, Value = T>>(self) {
        self.owner.tag = Sum::<S, W>::code::<P>();
    }

    fn vacate(self) -> &'a mut Sum<S, W> {
        self.owner.tag = W::ZERO;
        self.owner
    }

    pub fn withdraw(self) -> Occupied<'a, T> {
        unsafe { slot::raw::Guard::occupied(self.vacate().value.as_mut_ptr().cast()) }
    }

    pub fn take(self) -> (T, Empty<'a, S, W>) {
        let root = self.vacate();
        let value = unsafe { root.value.as_ptr().cast::<T>().read() };
        (value, Empty(root))
    }
}

type Split<'a, S, W, G> = (Space<'a, S, G>, Reserve<'a, S, W, G>);

impl<'a, S: Shape, W: num::raw::Word> Empty<'a, S, W> {
    pub fn insert<P: Path<S>>(
        self,
        value: P::Value,
    ) -> Arm<'a, Leaf<P::Value>, W, &'a mut Sum<S, W>> {
        let root = self.0;
        payload::<S, P>(&mut root.value).write(value);
        root.tag = Sum::<S, W>::code::<P>();
        let bound = root.bound;
        Arm::new(root, P::INDEX, bound)
    }

    pub fn reserve<'i, B, N>(self, _: Seed<'i, B, N>) -> Split<'a, S, W, Identity<'i, 0, B>> {
        let root = self.0;
        (
            Space(&mut root.value, PhantomData, root.bound),
            Reserve(&mut root.tag, PhantomData, root.bound),
        )
    }
}

impl<S: Shape, G> Space<'_, S, G> {
    pub fn place<P: Path<S>>(
        &mut self,
        _: &Reserve<'_, S, impl num::raw::Word, G>,
    ) -> Vacant<'_, P::Value, G> {
        Vacant::place(payload::<S, P>(self.0), self.2)
    }
}

impl<S: Shape, W: num::raw::Word, G> Reserve<'_, S, W, G> {
    pub fn insert<P: Path<S>>(self, value: Occupied<'_, P::Value, G>) {
        forget(value);
        self.publish::<P>();
    }

    fn publish<P: Path<S>>(self) {
        *self.0 = Sum::<S, W>::code::<P>();
    }
}

impl<S: Shape, W: num::raw::Word, G, T, D> Publish<'_, S, W, G, T, D> {
    pub fn insert<P: Path<S, Value = D>>(self, value: Occupied<'_, T, G>) {
        forget(value);
        self.0.publish::<P>();
    }
}

type Nested<A, B, M, H, X, F = ()> = Product<A, B, Product<(), M, H, X>, F>;
type Changed<'a, S, W, G, A, B, M, H, X, Y, E> = Result<
    (
        Occupied<'a, Product<(), M, H, Y>, G>,
        Publish<'a, S, W, G, Product<(), M, H, Y>, Nested<A, B, M, H, Y>>,
    ),
    Rejected<Occupied<'a, Product<(), M, H, X>>, E>,
>;

impl<'a, S: Shape, W: num::raw::Word, A: Copy, B: Copy, M, H, X, F>
    Arm<'a, Leaf<Nested<A, B, M, H, X, F>>, W, &'a mut Sum<S, W>>
{
    pub fn try_change<'i, Y, E, P, N>(
        self,
        _: Seed<'i, P, N>,
    ) -> Changed<'a, S, W, Identity<'i, 0, P>, A, B, M, H, X, Y, E>
    where
        Y: TryFrom<X, Error = Rejected<X, E>>,
    {
        const {
            assert!(align_of::<Nested<A, B, M, H, Y>>() <= align_of::<S>());
            assert!(size_of::<Nested<A, B, M, H, Y>>() <= size_of::<S>());
            assert!(
                offset_of!(Nested<A, B, M, H, X, F>, head)
                    == offset_of!(Nested<A, B, M, H, Y>, head)
            );
            assert!(
                offset_of!(Product<(), M, H, X>, body) == offset_of!(Product<(), M, H, Y>, body)
            );
        }
        let root = self.owner;
        root.tag = W::ZERO;
        let base = root.value.as_mut_ptr();
        let old = base.cast::<Nested<A, B, M, H, X, F>>();
        let new = base.cast::<Nested<A, B, M, H, Y>>();
        unsafe {
            (&raw mut (*old).body).drop_in_place();
            let field = &raw mut (*old).head.body;
            let value = match Y::try_from(field.read()) {
                Ok(value) => value,
                Err(rejected) => {
                    let (value, error) = rejected.into_parts();
                    field.write(value);
                    return Err(Rejected::new(
                        slot::raw::Guard::occupied(&raw mut (*old).head),
                        error,
                    ));
                }
            };
            (&raw mut (*new).head.body).write(value);
            let head = Occupied::live(slot::raw::Guard::new(&mut (*new).head), root.bound);
            let reserve = Reserve(&mut root.tag, PhantomData, root.bound);
            Ok((head, Publish(reserve, PhantomData)))
        }
    }
}
