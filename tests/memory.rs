use o3::{
    data::{map, set},
    proof::range,
    store::{layout, vector},
};
use std::{alloc, cell};

struct Meter;

thread_local! {
    static LEFT: cell::Cell<usize> = const { cell::Cell::new(usize::MAX) };
    static HELD: cell::Cell<isize> = const { cell::Cell::new(0) };
}

// SAFETY: every call is answered by the system allocator or refused with null
unsafe impl alloc::GlobalAlloc for Meter {
    unsafe fn alloc(&self, spec: alloc::Layout) -> *mut u8 {
        use std::ptr::null_mut;
        match LEFT.get() {
            0 => return null_mut(),
            usize::MAX => {}
            left => LEFT.set(left - 1),
        }
        HELD.set(HELD.get() + spec.size() as isize);
        // SAFETY: the caller's layout, unchanged
        unsafe { alloc::System.alloc(spec) }
    }

    unsafe fn dealloc(&self, at: *mut u8, spec: alloc::Layout) {
        HELD.set(HELD.get() - spec.size() as isize);
        // SAFETY: made by `alloc` above with this layout
        unsafe { alloc::System.dealloc(at, spec) }
    }
}

#[global_allocator]
static METER: Meter = Meter;

fn refused<T>(left: usize, make: impl FnOnce() -> Result<T, layout::Starved>) -> usize {
    LEFT.set(left);
    let made = make();
    LEFT.set(usize::MAX);
    match made {
        Ok(_) => panic!("memory out of nothing"),
        Err(layout::Starved(spec)) => spec.size(),
    }
}

#[test]
fn starved() {
    use o3::{data::bytes::json::Strings, proof::range::Degree};
    let rows = range::Fitted::fixed::<5>();
    let count = range::Fitted::<u32, Degree<9>>::fixed::<7>();
    let held = HELD.get();
    assert_eq!(refused(0, || map::Chart::<u64, u64>::new(rows)), 16 * 24);
    assert_eq!(refused(0, set::Grove::<4096, 65>::new), 65 * 8);
    assert_eq!(refused(0, || vector::Pile::<u16>::reserve(count)), 14);
    assert_eq!(refused(0, || vector::Pile::string(count)), 7);
    let list = Strings::read("[]").expect("a list");
    assert_eq!(refused(0, || Strings::<Vec<u8>>::try_from(list)), 2);
    for (left, size) in [(0, 16 * 16), (1, 5 * 32)] {
        use o3::data::map::Counts;
        use std::{hash::RandomState, num::NonZeroU32};
        let salt = RandomState::new();
        let made = || Counts::<u64, _>::new(salt, rows, NonZeroU32::MIN);
        assert_eq!(refused(left, made), size);
    }
    assert_eq!(HELD.get(), held);
}

#[test]
fn returned() {
    let held = HELD.get();
    let rows = range::Fitted::fixed::<5>();
    let chart = map::Chart::<u64, u64>::new(rows).expect("memory");
    let grove = set::Grove::<4096, 65>::new().expect("memory");
    let pile = vector::Pile::<u16>::reserve(rows).expect("memory");
    assert_eq!(HELD.get() - held, 16 * 24 + 65 * 8 + 10);
    drop((chart, grove, pile));
    assert_eq!(HELD.get(), held);
}
