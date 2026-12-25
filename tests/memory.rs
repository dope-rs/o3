use o3::{data::map, proof::range, store::layout};
use std::{alloc, cell, hash};

struct Meter;

thread_local! {
    static LEFT: cell::Cell<usize> = const { cell::Cell::new(usize::MAX) };
    static HELD: cell::Cell<usize> = const { cell::Cell::new(0) };
}

// SAFETY: every call is answered by the system allocator or refused with null
unsafe impl alloc::GlobalAlloc for Meter {
    unsafe fn alloc(&self, spec: alloc::Layout) -> *mut u8 {
        let Some(left) = LEFT.get().checked_sub(1) else {
            use std::ptr::null_mut;
            return null_mut();
        };
        LEFT.set(left);
        HELD.set(HELD.get().wrapping_add(spec.size()));
        // SAFETY: the caller's layout, unchanged
        unsafe { alloc::System.alloc(spec) }
    }

    unsafe fn dealloc(&self, at: *mut u8, spec: alloc::Layout) {
        HELD.set(HELD.get().wrapping_sub(spec.size()));
        // SAFETY: made by `alloc` above with this layout
        unsafe { alloc::System.dealloc(at, spec) }
    }
}

#[global_allocator]
static METER: Meter = Meter;

/// asks for these pieces one after the other; the one that is refused is told, and none is held then
fn asks<T>(pieces: &[usize], make: impl Fn() -> Result<T, layout::Starved>) {
    let held = HELD.get();
    for (left, size) in pieces.iter().enumerate() {
        LEFT.set(left);
        let made = make();
        LEFT.set(usize::MAX);
        assert_eq!(made.err().map(|cause| cause.0.size()), Some(*size));
        assert_eq!(HELD.get(), held);
    }
    let made = make();
    let more = HELD.get().wrapping_sub(held);
    assert!(made.is_ok() && more >= pieces.iter().sum());
    drop(made);
    assert_eq!(HELD.get(), held);
}

/// who asks for how much
#[test]
fn asked() {
    use o3::{
        data::{
            map::Chart,
            set::{Grove, Marks},
        },
        proof::range::Degree,
        store::vector::Pile,
    };
    let rows = range::Fitted::fixed::<6>();
    let seven = range::Fitted::<u32, Degree<9>>::fixed::<7>();
    asks(&[14], || Pile::<u16>::reserve(seven));
    asks(&[7], || Pile::string(seven));
    asks(&[2], || {
        use o3::data::bytes::json::Strings;
        Strings::<Vec<u8>>::try_from(Strings::read("[]").expect("a list"))
    });
    asks(&[16 * 24], || Chart::<u64, u64>::new(rows));
    asks(&[16 * 16, 5 * 32], counts);
    asks(&[65 * 8], Grove::<4096, 65>::new);
    asks(&[3 * 8], Marks::<3>::new);
}

/// one of each key at most, and five keys
fn counts() -> Result<map::Counts<u64, hash::RandomState>, layout::Starved> {
    use std::num::NonZeroU32;
    let salt = hash::RandomState::new();
    map::Counts::new(salt, range::Fitted::fixed::<5>(), NonZeroU32::MIN)
}

/// what is over gives its memory back, and what is used again asks for no more
#[test]
fn reused() {
    let mut counts = counts().expect("memory");
    let held = HELD.get();
    for key in 0..100 {
        use o3::data::bytes::write::Spill;
        assert!(counts.take(key).is_ok());
        let mut text = Spill::new(&mut []);
        text.run("on the heap");
        assert!(text.is_heap());
    }
    assert_eq!(HELD.get(), held);
}
