use crate::{
    proof::{self, decimal, outcome, range, width},
    store::{self, slot, zero},
};
use std::{mem, num};

type Count<W, const N: usize> = range::Fitted<W, range::Degree<N>>;

pub struct Items<T, W, const N: usize> {
    array: [mem::MaybeUninit<T>; N],
    live: Count<W, N>,
}

impl<T: Copy, W: Copy, const N: usize> Copy for Items<T, W, N> {}
impl<T: Copy, W: Copy, const N: usize> Clone for Items<T, W, N> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T, W: zero::Pod, const N: usize> proof::Primal for Items<T, W, N> {
    const BLANK: Self = Self::blank();
}

impl<T, W: zero::Pod, const N: usize> Items<T, W, N> {
    const fn blank() -> Self {
        const { assert!(N as u128 <= W::MOST) }
        Self {
            array: [const { mem::MaybeUninit::uninit() }; N],
            live: range::Fitted::ZERO,
        }
    }

    fn edit(&mut self) -> &mut [T] {
        let front = slot::Ordinal::front(&mut self.array, self.live.fit());
        // SAFETY: exclusive initialized prefix of the inline array
        unsafe { front.assume_init_mut() }
    }
}

pub struct Bitwise;
pub struct Winding;

pub trait Custody<T, W, const N: usize> {
    type Chassis: proof::Primal;
    fn new(items: Items<T, W, N>) -> Self::Chassis;
    fn parts(owner: &Self::Chassis) -> &Items<T, W, N>;
    fn get_mut(owner: &mut Self::Chassis) -> &mut Items<T, W, N>;
}

impl<T: Copy, W: zero::Pod, const N: usize> Custody<T, W, N> for Bitwise {
    type Chassis = Items<T, W, N>;

    fn new(items: Items<T, W, N>) -> Self::Chassis {
        items
    }
    fn parts(owner: &Self::Chassis) -> &Items<T, W, N> {
        owner
    }
    fn get_mut(owner: &mut Self::Chassis) -> &mut Items<T, W, N> {
        owner
    }
}

pub struct Living<T, W: zero::Pod, const N: usize>(Items<T, W, N>);

impl<T, W: zero::Pod, const N: usize> proof::Primal for Living<T, W, N> {
    const BLANK: Self = Self(proof::Primal::BLANK);
}

impl<T, W: zero::Pod, const N: usize> Drop for Living<T, W, N> {
    fn drop(&mut self) {
        // SAFETY: final exclusive access to the initialized prefix
        unsafe {
            use std::ptr::drop_in_place;
            drop_in_place(self.0.edit())
        }
    }
}

impl<T, W: zero::Pod, const N: usize> Custody<T, W, N> for Winding {
    type Chassis = Living<T, W, N>;

    fn new(items: Items<T, W, N>) -> Self::Chassis {
        Living(items)
    }
    fn parts(owner: &Self::Chassis) -> &Items<T, W, N> {
        &owner.0
    }
    fn get_mut(owner: &mut Self::Chassis) -> &mut Items<T, W, N> {
        &mut owner.0
    }
}

pub struct Borne<T, W, const N: usize, P: Custody<T, W, N>>(P::Chassis);

pub struct Vacancy<'a, T, W: zero::Pod, const N: usize> {
    items: &'a mut Items<T, W, N>,
    end: Count<W::Ordinate, N>,
}

pub struct Top<'a, T, W, const N: usize> {
    items: &'a mut Items<T, W, N>,
    last: Count<num::NonZeroUsize, N>,
}

impl<T: Copy, W: zero::Pod, const N: usize> Copy for Borne<T, W, N, Bitwise> {}
impl<T: Copy, W: zero::Pod, const N: usize> Clone for Borne<T, W, N, Bitwise> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T, W, const N: usize, P: Custody<T, W, N>> proof::Primal for Borne<T, W, N, P> {
    const BLANK: Self = Self(proof::Primal::BLANK);
}

impl<T, W: zero::Pod, const N: usize, P: Custody<T, W, N>> Borne<T, W, N, P> {
    /// `BLANK` made where it stands: a constant is copied with all its empty places.
    pub fn blank() -> Self {
        Self(P::new(Items::blank()))
    }

    pub fn count(&self) -> Count<W, N> {
        P::parts(&self.0).live
    }

    pub fn last(&mut self) -> Result<Top<'_, T, W, N>, outcome::Dry> {
        let items = P::get_mut(&mut self.0);
        Ok(Top {
            last: items.live.last()?.fit(),
            items,
        })
    }

    pub fn vacant(&mut self) -> Result<Vacancy<'_, T, W, N>, outcome::Crowded<Count<W, N>>> {
        let items = P::get_mut(&mut self.0);
        Ok(Vacancy {
            end: items.live.next()?,
            items,
        })
    }
}

impl<W: zero::Pod, const N: usize> Borne<u8, W, N, Bitwise> {
    /// all of them behind the last one, or none
    pub(crate) fn append(&mut self, bytes: &[u8]) -> Result<(), outcome::Dearth<usize, usize>> {
        let live: Count<usize, N> = self.0.live.fit();
        let end = live.admit(bytes.len())?;
        let room = slot::Ordinal::front(&mut self.0.array, end);
        room[live.get()..].write_copy_of_slice(bytes);
        self.0.live = end.fit();
        Ok(())
    }
}

impl<T, W: zero::Pod, const N: usize> Borne<T, W, N, Winding> {
    /// All `N`, once no place is vacant.
    pub fn whole(mut self) -> Result<[T; N], Self> {
        use std::mem::ManuallyDrop;
        if self.vacant().is_ok() {
            return Err(self);
        }
        let owner = ManuallyDrop::new(self);
        let all = (&raw const owner.0.0.array).cast::<[T; N]>();
        // SAFETY: all `N` are live, and they leave once, for nothing drops their owner
        Ok(unsafe { all.read() })
    }
}

impl<T, W: zero::Pod, const N: usize> Vacancy<'_, T, W, N> {
    pub fn insert(self, item: T) -> Count<W, N> {
        slot::Ordinal::at(&mut self.items.array, self.end.fit()).write(item);
        self.items.live = self.end.fit();
        self.items.live
    }
}

impl<T, W: zero::Pod, const N: usize> Top<'_, T, W, N> {
    pub fn take(self) -> T {
        self.items.live = self.last.prior().fit();
        let cell = slot::Ordinal::at(&self.items.array, self.last);
        // SAFETY: sole transfer of the detached last item
        unsafe { cell.assume_init_read() }
    }
}

impl<T, W: zero::Pod, const N: usize, P: Custody<T, W, N>> AsRef<[T]> for Borne<T, W, N, P> {
    fn as_ref(&self) -> &[T] {
        let items = P::parts(&self.0);
        let front = slot::Ordinal::front(&items.array, items.live.fit());
        // SAFETY: shared initialized prefix of the inline array
        unsafe { front.assume_init_ref() }
    }
}

impl<W: zero::Pod, const N: usize> store::Steady for Borne<u8, W, N, Bitwise> {
    const TEXT: store::Sealed = store::Sealed(false);
}

impl<W: zero::Pod, const N: usize> From<range::Slice<'_, N>> for Borne<u8, W, N, Bitwise> {
    fn from(source: range::Slice<'_, N>) -> Self {
        let mut owner = Self::blank();
        let count = source.count();
        slot::Ordinal::front(&mut owner.0.array, count).write_copy_of_slice(source.bytes());
        owner.0.live = count.fit();
        owner
    }
}

impl<I: width::Bitwidth, W: zero::Pod, const N: usize> From<&decimal::Printer<I>>
    for Borne<u8, W, N, Bitwise>
{
    fn from(number: &decimal::Printer<I>) -> Self {
        let mut owner = Self::blank();
        let count = number.width().fit();
        number.emit(slot::Ordinal::front(&mut owner.0.array, count));
        owner.0.live = count.fit();
        owner
    }
}

impl<T: Copy + PartialEq, W: zero::Pod, const N: usize> PartialEq for Borne<T, W, N, Bitwise> {
    fn eq(&self, other: &Self) -> bool {
        self.as_ref() == other.as_ref()
    }
}

impl<T: Copy + Eq, W: zero::Pod, const N: usize> Eq for Borne<T, W, N, Bitwise> {}

const _: () = {
    use std::mem::needs_drop;

    assert!(size_of::<Borne<u8, u8, 127, Bitwise>>() == 128);
    assert!(size_of::<Borne<u8, u32, 32, Winding>>() == 36);
    assert!(!needs_drop::<Borne<u8, u8, 32, Bitwise>>());
};
