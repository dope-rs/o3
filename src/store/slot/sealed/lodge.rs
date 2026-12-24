use std::mem;

/// a box of two parts: what stays in it, and a place where one guest follows the other
///
/// ```
/// use o3::store::slot::Lodge;
///
/// let mut empty = Lodge::new(vec![1]);
/// empty.keep.push(2);
/// let mut held = empty.write("limit");
/// held.keep.push(3);
/// let (guest, empty) = held.take();
/// assert_eq!((guest, &empty.keep[..]), ("limit", &[1, 2, 3][..]));
/// ```
#[repr(C, align(64))]
pub struct Lodge<G, K> {
    pub guest: G,
    pub keep: K,
}

impl<G, K> Lodge<mem::MaybeUninit<G>, K> {
    pub fn new(keep: K) -> Box<Self> {
        Box::new(Self {
            guest: mem::MaybeUninit::uninit(),
            keep,
        })
    }

    pub fn write(mut self: Box<Self>, guest: G) -> Box<Lodge<G, K>> {
        self.guest.write(guest);
        // SAFETY: the guest is there, and `repr(C)` lays both out alike
        unsafe { Box::from_raw(Box::into_raw(self).cast()) }
    }
}

impl<G, K> Lodge<G, K> {
    pub fn take(self: Box<Self>) -> (G, Box<Lodge<mem::MaybeUninit<G>, K>>) {
        let empty = Box::into_raw(self).cast::<Lodge<mem::MaybeUninit<G>, K>>();
        // SAFETY: `repr(C)` lays both out alike, and nobody can ask the place again
        unsafe { ((*empty).guest.assume_init_read(), Box::from_raw(empty)) }
    }
}
