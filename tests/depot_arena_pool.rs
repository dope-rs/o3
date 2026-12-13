pub mod common;

use o3::depot::{
    arena::pool::{raw::Unique, recycle},
    capacity::Count,
};

#[test]
fn fills_disjoint_residents() {
    let pool = recycle::Store::<[u8; 2]>::try_new(Count::new(2)).expect("two residents");
    let header = pool.vacancies();
    {
        let mut first = header.take().expect("first resident");
        // SAFETY: one of the two entries is retained and the pool is exclusively local.
        let mut second = unsafe { Unique::take(header) };
        first.get_mut().get_mut().copy_from_slice(&[10, 11]);
        second.get_mut().get_mut().copy_from_slice(&[20, 21]);
        assert!(header.take().is_none());
        drop(second);
        // SAFETY: first still holds one slot and dropping second just recycled the only other slot.
        let recycled = unsafe { Unique::take(header) };
        assert_eq!(recycled.get().get_ref(), &[20, 21]);
        assert!(header.take().is_none());
    }
    let first = header.take().expect("recycled resident");
    let second = header.take().expect("second recycled resident");
    assert!(header.take().is_none());
    let values = [*first.get().get_ref(), *second.get().get_ref()];
    assert!(matches!(
        values,
        [[10, 11], [20, 21]] | [[20, 21], [10, 11]]
    ));
    let empty = recycle::Store::<[u8; 2]>::try_new(Count::EMPTY).expect("zero resident allocation");
    assert!(empty.take().is_none());
}
