use std::cell::Cell;

use o3::mem::{credit::fair, raw};

#[test]
fn computes_waiting_demand() {
    let held = Cell::new([1, u32::MAX, 1]);
    assert_eq!(
        raw::demand(&held, &[u32::MAX, u32::MAX, 2], [u32::MAX, u32::MAX, 4]),
        [1, u32::MAX, 3],
    );
}

#[test]
fn accepts_empty_domain() {
    let held = Cell::<[u32; 0]>::new([]);
    let shared = Cell::new([]);
    assert_eq!(raw::demand(&held, &[], []), []);
    assert!(raw::try_acquire::<false, 0, _, _, ()>(&held, &shared, &[], []).is_ok());
    assert!(
        raw::try_acquire::<true, 0, _, _, fair::Cause<u32, 0>>(&held, &shared, &[], []).is_ok()
    );
    // SAFETY: an empty acquisition and its exact refund touch no account.
    unsafe { raw::acquire_raw(&held, &shared, &[], []) };
    unsafe { raw::release_raw(&held, &shared, &[], []) };
    assert_eq!((held.get(), shared.get()), ([], []));
}

#[test]
fn protects_and_shares() {
    let [axis] = fair::Axis::ALL;
    let first = Cell::new([0u32]);
    let second = Cell::new([0u32]);
    let shared = Cell::new([4]);
    raw::try_acquire::<true, 1, _, _, fair::Cause<u32>>(&first, &shared, &[2], [3]).unwrap();
    raw::try_acquire::<true, 1, _, _, fair::Cause<u32>>(&first, &shared, &[2], [3]).unwrap();
    raw::try_acquire::<true, 1, _, _, fair::Cause<u32>>(&second, &shared, &[2], [2]).unwrap();
    assert_eq!((first.get(), second.get(), shared.get()), ([6], [2], [0]));

    // SAFETY: this returns the first lane's original three-unit acquisition.
    unsafe { raw::release_raw(&first, &shared, &[2], [3]) };
    raw::try_acquire::<true, 1, _, _, fair::Cause<u32>>(&second, &shared, &[2], [1]).unwrap();
    assert_eq!((first.get(), second.get(), shared.get()), ([3], [3], [2]));
    assert_eq!(
        raw::try_acquire::<true, 1, _, _, fair::Cause<u32>>(&first, &shared, &[2], [9])
            .unwrap_err(),
        fair::Cause::Exhausted {
            axis,
            required: 9,
            available: 2,
        }
    );

    // SAFETY: each lane returns its remaining disjoint acquisitions exactly once.
    unsafe { raw::release_raw(&first, &shared, &[2], [3]) };
    unsafe { raw::release_raw(&second, &shared, &[2], [3]) };
    assert_eq!((first.get(), second.get(), shared.get()), ([0], [0], [4]));
}

#[test]
fn uses_full_width() {
    let [axis] = fair::Axis::ALL;
    let held = Cell::new([0usize]);
    let shared = Cell::new([usize::MAX]);
    raw::try_acquire::<true, 1, _, _, fair::Cause<usize>>(&held, &shared, &[0], [usize::MAX])
        .unwrap();
    assert_eq!((held.get(), shared.get()), ([usize::MAX], [0]));
    assert_eq!(
        raw::try_acquire::<true, 1, _, _, fair::Cause<usize>>(&held, &shared, &[0], [1])
            .unwrap_err(),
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
    assert!(raw::try_acquire::<false, 2, _, _, ()>(&held, &shared, &[2, 20], [6, 60]).is_ok());
    assert_eq!((held.get(), shared.get()), ([0, 0], [4, 40]));
    assert_eq!(
        raw::try_acquire::<true, 2, _, _, fair::Cause<u32, 2>>(
            &held,
            &shared,
            &[2, 20],
            [6, 61],
        )
        .unwrap_err(),
        fair::Cause::Exhausted {
            axis,
            required: 41,
            available: 40,
        }
    );
    assert_eq!((held.get(), shared.get()), ([0, 0], [4, 40]));
    raw::try_acquire::<true, 2, _, _, fair::Cause<u32, 2>>(&held, &shared, &[2, 20], [6, 60])
        .unwrap();
    assert_eq!((held.get(), shared.get()), ([6, 60], [0, 0]));
    // SAFETY: these unchanged accounts hold the exact two-axis acquisition.
    unsafe { raw::release_raw(&held, &shared, &[2, 20], [6, 60]) };
    assert_eq!((held.get(), shared.get()), ([0, 0], [4, 40]));
}

#[test]
fn overflows_late_axis() {
    let [_, axis] = fair::Axis::ALL;
    let held = Cell::new([0u32; 2]);
    let shared = Cell::new([u32::MAX; 2]);
    raw::try_acquire::<true, 2, _, _, fair::Cause<u32, 2>>(
        &held,
        &shared,
        &[0; 2],
        [u32::MAX; 2],
    )
    .unwrap();
    assert_eq!(
        raw::try_acquire::<true, 2, _, _, fair::Cause<u32, 2>>(
            &held, &shared, &[0; 2], [0, 1],
        ).unwrap_err(),
        fair::Cause::Overflow {
            axis,
            held: u32::MAX,
            requested: 1,
        }
    );
    assert_eq!((held.get(), shared.get()), ([u32::MAX; 2], [0, 0]));
}
