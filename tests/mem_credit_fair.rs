use std::cell::Cell;

use o3::mem::{self, credit::fair};

#[test]
fn computes_waiting_demand() {
    let held = Cell::new([1, u32::MAX, 1]);
    assert_eq!(
        mem::raw::Amount::demand([u32::MAX, u32::MAX, 4], &held, &[u32::MAX, u32::MAX, 2]),
        [1, u32::MAX, 3],
    );
}

#[test]
fn accepts_empty_domain() {
    let held = Cell::<[u32; 0]>::new([]);
    let shared = Cell::new([]);
    assert_eq!(mem::raw::Amount::demand([], &held, &[]), []);
    assert!(mem::raw::Amount::try_acquire::<false>([], &held, &shared, &[]).is_ok());
    assert!(mem::raw::Amount::try_acquire::<true>([], &held, &shared, &[]).is_ok());
    // SAFETY: an empty acquisition and its exact refund touch no account.
    unsafe { mem::raw::Amount::acquire([], &held, &shared, &[]) };
    unsafe { mem::raw::Amount::release([], &held, &shared, &[]) };
    assert_eq!((held.get(), shared.get()), ([], []));
}

#[test]
fn protects_and_shares() {
    let [axis] = fair::Axis::ALL;
    let first = Cell::new([0u32]);
    let second = Cell::new([0u32]);
    let shared = Cell::new([4]);
    mem::raw::Amount::try_acquire::<true>([3], &first, &shared, &[2])
        .expect("admitted acquisition");
    mem::raw::Amount::try_acquire::<true>([3], &first, &shared, &[2])
        .expect("admitted acquisition");
    mem::raw::Amount::try_acquire::<true>([2], &second, &shared, &[2])
        .expect("admitted acquisition");
    assert_eq!((first.get(), second.get(), shared.get()), ([6], [2], [0]));

    // SAFETY: this returns the first lane's original three-unit acquisition.
    unsafe { mem::raw::Amount::release([3], &first, &shared, &[2]) };
    mem::raw::Amount::try_acquire::<true>([1], &second, &shared, &[2])
        .expect("admitted acquisition");
    assert_eq!((first.get(), second.get(), shared.get()), ([3], [3], [2]));
    assert_eq!(
        mem::raw::Amount::try_acquire::<true>([9], &first, &shared, &[2])
            .err()
            .expect("rejected acquisition"),
        fair::Cause::Exhausted {
            axis,
            required: 9,
            available: 2,
        }
    );

    // SAFETY: each lane returns its remaining disjoint acquisitions exactly once.
    unsafe { mem::raw::Amount::release([3], &first, &shared, &[2]) };
    unsafe { mem::raw::Amount::release([3], &second, &shared, &[2]) };
    assert_eq!((first.get(), second.get(), shared.get()), ([0], [0], [4]));
}

#[test]
fn uses_full_width() {
    let [axis] = fair::Axis::ALL;
    let held = Cell::new([0usize]);
    let shared = Cell::new([usize::MAX]);
    mem::raw::Amount::try_acquire::<true>([usize::MAX], &held, &shared, &[0])
        .expect("admitted acquisition");
    assert_eq!((held.get(), shared.get()), ([usize::MAX], [0]));
    assert_eq!(
        mem::raw::Amount::try_acquire::<true>([1], &held, &shared, &[0])
            .err()
            .expect("rejected acquisition"),
        fair::Cause::Overflow {
            axis,
            held: usize::MAX,
            requested: 1,
        }
    );
}

#[test]
fn rejects_late_axis() {
    let [_, axis] = fair::Axis::ALL;
    let held = Cell::new([0u32; 2]);
    let shared = Cell::new([4, 40]);
    assert!(mem::raw::Amount::try_acquire::<false>([6, 60], &held, &shared, &[2, 20]).is_ok());
    assert_eq!((held.get(), shared.get()), ([0, 0], [4, 40]));
    assert_eq!(
        mem::raw::Amount::try_acquire::<true>([6, 61], &held, &shared, &[2, 20])
            .err()
            .expect("rejected acquisition"),
        fair::Cause::Exhausted {
            axis,
            required: 41,
            available: 40,
        }
    );
    assert_eq!((held.get(), shared.get()), ([0, 0], [4, 40]));
    mem::raw::Amount::try_acquire::<true>([6, 60], &held, &shared, &[2, 20])
        .expect("admitted acquisition");
    assert_eq!((held.get(), shared.get()), ([6, 60], [0, 0]));
    // SAFETY: these unchanged accounts hold the exact two-axis acquisition.
    unsafe { mem::raw::Amount::release([6, 60], &held, &shared, &[2, 20]) };
    assert_eq!((held.get(), shared.get()), ([0, 0], [4, 40]));
}

#[test]
fn overflows_late_axis() {
    let [_, axis] = fair::Axis::ALL;
    let held = Cell::new([0u32; 2]);
    let shared = Cell::new([u32::MAX; 2]);
    mem::raw::Amount::try_acquire::<true>([u32::MAX; 2], &held, &shared, &[0; 2])
        .expect("admitted acquisition");
    assert_eq!(
        mem::raw::Amount::try_acquire::<true>([0, 1], &held, &shared, &[0; 2])
            .err()
            .expect("rejected acquisition"),
        fair::Cause::Overflow {
            axis,
            held: u32::MAX,
            requested: 1,
        }
    );
    assert_eq!((held.get(), shared.get()), ([u32::MAX; 2], [0, 0]));
}
