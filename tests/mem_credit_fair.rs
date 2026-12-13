use std::{cell::Cell, fmt::Debug};

use o3::mem::{self, credit::fair};

#[test]
fn splits_retained_request() {
    let request = fair::Request::<usize, 3, 0, 3>::new([1, 2, 17]);
    let (data, retained) = request.split::<1, 1, 2>();
    let (values, bytes) = retained.split::<1, 2, 1>();
    assert_eq!(data, fair::Request::new([1]));
    assert_eq!(values, fair::Request::new([2]));
    assert_eq!(
        bytes.split::<1, 3, 0>(),
        (fair::Request::new([17]), fair::Request::new([]))
    );
}

#[test]
fn retains_compact_amounts() {
    use o3::mem::{
        credit::fair::{Bytes, Counted, Data, Units, Value},
        raw::Amount as _,
    };
    use std::num::NonZero;

    let values = NonZero::<u32>::new(2).expect("two values");
    let value = Value::new(Counted::new(u32::MAX, values));
    let bytes = u32::MAX as usize;
    assert_eq!(value.get(), [1, 2, bytes]);
    assert_eq!(value.retained().get(), [0, 2, bytes]);
    assert_eq!(Value::new(Bytes::ZERO).get(), [1, 1, 0]);
    assert_eq!(Value::saved([0, bytes]).get(), [0, 0, bytes]);

    let held = Cell::new([0; 3]);
    let shared = Cell::new([1, 2, bytes]);
    let reserve = [0; 3];
    value
        .try_acquire::<true>(&held, &shared, &reserve)
        .expect("fits");
    // SAFETY: these disjoint components exactly partition the acquisition above.
    unsafe {
        Data.release(&held, &shared, &reserve);
        assert_eq!(held.get(), value.retained().get());
        Units::<true>(NonZero::new(bytes).expect("positive bytes"))
            .release(&held, &shared, &reserve);
        assert_eq!(held.get(), [0, 2, 0]);
        Units::<false>(NonZero::new(2).expect("two values")).release(&held, &shared, &reserve);
    }
    assert_eq!(shared.get(), [1, 2, bytes]);
}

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
fn protects_and_shares() -> Result<(), fair::Cause<u32>> {
    let [axis] = fair::Axis::ALL;
    let first = Cell::new([0u32]);
    let second = Cell::new([0u32]);
    let shared = Cell::new([4]);
    mem::raw::Amount::try_acquire::<true>([3], &first, &shared, &[2])?;
    mem::raw::Amount::try_acquire::<true>([3], &first, &shared, &[2])?;
    mem::raw::Amount::try_acquire::<true>([2], &second, &shared, &[2])?;
    assert_eq!((first.get(), second.get(), shared.get()), ([6], [2], [0]));

    // SAFETY: this returns the first lane's original three-unit acquisition.
    unsafe { mem::raw::Amount::release([3], &first, &shared, &[2]) };
    mem::raw::Amount::try_acquire::<true>([1], &second, &shared, &[2])?;
    assert_eq!((first.get(), second.get(), shared.get()), ([3], [3], [2]));
    assert_eq!(
        mem::raw::Amount::try_acquire::<true>([9], &first, &shared, &[2]),
        Err(fair::Cause::Exhausted {
            axis,
            required: 9,
            available: 2,
        })
    );

    // SAFETY: each lane returns its remaining disjoint acquisitions exactly once.
    unsafe { mem::raw::Amount::release([3], &first, &shared, &[2]) };
    unsafe { mem::raw::Amount::release([3], &second, &shared, &[2]) };
    assert_eq!((first.get(), second.get(), shared.get()), ([0], [0], [4]));
    Ok(())
}

#[test]
fn overflow_keeps_balances() {
    use mem::raw::{Amount, Word};

    fn check<W: Word + Debug, const N: usize>(max: W, next: [W; N], axis: fair::Axis<N>) {
        let zero = [W::ZERO; N];
        let held = Cell::new(zero);
        let shared = Cell::new([max; N]);
        [max; N]
            .try_acquire::<true>(&held, &shared, &zero)
            .expect("full width");
        assert_eq!((held.get(), shared.get()), ([max; N], zero));
        assert_eq!(
            next.try_acquire::<true>(&held, &shared, &zero),
            Err(fair::Cause::Overflow {
                axis,
                held: max,
                requested: W::ONE
            })
        );
        assert_eq!((held.get(), shared.get()), ([max; N], zero));
    }

    check(usize::MAX, [1], fair::Axis::ALL[0]);
    check(u32::MAX, [0, 1], fair::Axis::ALL[1]);
}

#[test]
fn rejects_late_axis() -> Result<(), fair::Cause<u32, 2>> {
    let [_, axis] = fair::Axis::ALL;
    let held = Cell::new([0u32; 2]);
    let shared = Cell::new([4, 40]);
    mem::raw::Amount::try_acquire::<false>([6, 60], &held, &shared, &[2, 20])?;
    assert_eq!((held.get(), shared.get()), ([0, 0], [4, 40]));
    assert_eq!(
        mem::raw::Amount::try_acquire::<true>([6, 61], &held, &shared, &[2, 20]),
        Err(fair::Cause::Exhausted {
            axis,
            required: 41,
            available: 40,
        })
    );
    assert_eq!((held.get(), shared.get()), ([0, 0], [4, 40]));
    mem::raw::Amount::try_acquire::<true>([6, 60], &held, &shared, &[2, 20])?;
    assert_eq!((held.get(), shared.get()), ([6, 60], [0, 0]));
    // SAFETY: these unchanged accounts hold the exact two-axis acquisition.
    unsafe { mem::raw::Amount::release([6, 60], &held, &shared, &[2, 20]) };
    assert_eq!((held.get(), shared.get()), ([0, 0], [4, 40]));
    Ok(())
}

#[test]
fn limits_request_axes() -> Result<(), fair::Cause<u32, 3>> {
    use mem::raw::Amount;

    let [_, _, axis] = fair::Axis::ALL;
    let (suffix, empty) = fair::Request::<u32, 3, 1, 2>::new([2, 17]).split::<2, 3, 0>();
    let held = Cell::new([7, 1, 2]);
    let shared = Cell::new([5, 1, 15]);
    let reserve = [0, 2, 3];
    assert_eq!(suffix.get(), [0, 2, 17]);
    assert_eq!(suffix.demand(&held, &reserve), [0, 1, 16]);
    assert_eq!(
        suffix.try_acquire::<true>(&held, &shared, &reserve),
        Err(fair::Cause::Exhausted {
            axis,
            required: 16,
            available: 15,
        })
    );
    assert_eq!(empty.demand(&held, &reserve), [0; 3]);
    empty.try_acquire::<true>(&held, &shared, &reserve)?;
    assert_eq!((held.get(), shared.get()), ([7, 1, 2], [5, 1, 15]));
    Ok(())
}
