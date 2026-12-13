pub trait Staged {
    const LEN: usize;

    unsafe fn retire(place: *mut Self, leftover: usize);
}

impl<T> Staged for (T,) {
    const LEN: usize = 1;

    unsafe fn retire(place: *mut Self, _: usize) {
        unsafe { place.drop_in_place() };
    }
}

impl<L: Staged, R: Staged> Staged for (L, R) {
    const LEN: usize = L::LEN + R::LEN;

    unsafe fn retire(place: *mut Self, leftover: usize) {
        unsafe {
            let left = &raw mut (*place).0;
            if leftover >= R::LEN {
                L::retire(left, leftover - R::LEN);
            } else {
                left.drop_in_place();
                R::retire(&raw mut (*place).1, leftover);
            }
        }
    }
}
